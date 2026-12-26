use super::{
    ActiveDialogue, AwbcProductExecutorSaveSnapshot, AwbcProductStepBuildError,
    AwbcProductStepExecutor, ProductChildFiber, ProductChildFiberOwner, ProductDialoguePhase,
    ProductLineTaskFiberPhase, ProductStepError,
};
use crate::awbc::fiber::{AwbcFiberStateSnapshot, FiberState, FiberStatus, FiberTerminalValue};
use crate::awbc::product_step::mapping::MappedEffect;
use crate::awbc::schema::{
    AwbcAudioArg, AwbcAudioCommand, AwbcAudioCommandId, AwbcAudioValueRef, AwbcBlock, AwbcBlockId,
    AwbcChoice, AwbcChoiceId, AwbcChoiceOption, AwbcConstant, AwbcConstantId, AwbcContentUnit,
    AwbcContentUnitId, AwbcDialogueContentTemplate, AwbcEffectKind, AwbcEffectPlan,
    AwbcEffectPlanId, AwbcEffectSetId, AwbcEntryId, AwbcFlowBinding, AwbcFlowExecutable,
    AwbcFrameLayout, AwbcFrameLayoutId, AwbcFrameSlot, AwbcFrameSlotRole, AwbcFunction,
    AwbcFunctionFlag, AwbcFunctionFlags, AwbcFunctionId, AwbcFunctionInputOwnership,
    AwbcFunctionKind, AwbcHostArgument, AwbcHostCall, AwbcHostCallId, AwbcHostCallMode,
    AwbcHostTaskPlanKind, AwbcInstruction, AwbcLineCancelHandler, AwbcPattern, AwbcPatternId,
    AwbcProgram, AwbcRegisterId, AwbcResumePoint, AwbcResumePointId, AwbcRuntimeType,
    AwbcRuntimeTypeShape, AwbcSafePointKind, AwbcSignature, AwbcSignatureId, AwbcStringId,
    AwbcTableRange, AwbcTaskClass, AwbcTaskPlan, AwbcTaskPolicy, AwbcTaskRequestProjection,
    AwbcTaskRestartPolicy, AwbcTerminator, AwbcTrapCode, AwbcTypeId,
};
use crate::effect::{LineEffectRequest, RuntimeAssertionGuardId, RuntimeAssertionProfile};
use crate::engine::{FlowExit, FlowFiberStatus};
use crate::entry::{FlowContractHash, RuntimeFlowExecutable};
use crate::pattern::RuntimeSemanticTypeId;
use crate::step::{
    RuntimeDiagnosticCategory, RuntimeHostCallId, RuntimeHostCallMode, RuntimeHostCallResult,
    RuntimeStepInput, RuntimeStepOptions, RuntimeStepStopReason,
};
use crate::task::{
    GenerationId, LogicalEpoch, NeedId, RuntimeNeedState, TaskEvent, TaskEventKind, TaskSequence,
};
use crate::value::{RuntimeFlowParameterBinding, RuntimePayload, RuntimeValue};
use arcweft_need::{Need, Progress};
use std::collections::BTreeMap;

fn product_snapshot(
    executor: &AwbcProductStepExecutor,
) -> crate::awbc::product_step::AwbcProductExecutorSnapshot {
    executor
        .snapshot()
        .expect("fixture Product snapshot is valid")
}

/// Add a real parent without renumbering the activation/callback fixture code.
fn dialogue_parent_program(
    mut program: AwbcProgram,
    content: AwbcContentUnitId,
    target_type: AwbcTypeId,
) -> AwbcProgram {
    program.content_units[content.index()].public_id =
        AwbcStringId(program.strings.len().try_into().unwrap());
    program.strings.push("line.fixture.dialogue".into());
    let group = &program.line_task_groups[program.content_units[content.index()]
        .line_task_group
        .unwrap()
        .index()];
    let result_type = group.result_type;
    let pattern = AwbcPatternId(program.patterns.len().try_into().unwrap());
    program.patterns.push(AwbcPattern::Bind {
        target: AwbcRegisterId(0),
        mutable: false,
        expected: Some(result_type),
    });
    let capture_types = program.signatures[program.functions[group.activation.index()]
        .signature
        .index()]
    .params
    .clone();
    let function = AwbcFunctionId(program.functions.len().try_into().unwrap());
    let layout = AwbcFrameLayoutId(program.frame_layouts.len().try_into().unwrap());
    let block = AwbcBlockId(program.blocks.len().try_into().unwrap());
    let resume = AwbcResumePointId(program.resume_points.len().try_into().unwrap());
    let instruction = u32::try_from(program.instructions.len()).unwrap();
    let unit = AwbcConstantId(program.constants.len().try_into().unwrap());
    let target = AwbcConstantId(unit.0 + 1);
    program.constants.extend([
        AwbcConstant::Unit,
        AwbcConstant::Opaque {
            ty: target_type,
            payload: unit,
        },
    ]);
    program.frame_layouts.push(AwbcFrameLayout {
        scopes: Vec::new(),
        slots: [result_type, target_type]
            .into_iter()
            .chain(capture_types.iter().copied())
            .map(|ty| AwbcFrameSlot {
                name: None,
                ty,
                role: AwbcFrameSlotRole::Temporary,
                scope_depth: 0,
            })
            .collect(),
        max_scope_depth: 0,
    });
    let signature = AwbcSignatureId(program.signatures.len().try_into().unwrap());
    program.signatures.push(AwbcSignature {
        params: Vec::new(),
        result: None,
        effects: AwbcEffectSetId(0),
    });
    for (index, ty) in capture_types.iter().enumerate() {
        let signature = AwbcSignatureId(program.signatures.len().try_into().unwrap());
        program.signatures.push(AwbcSignature {
            params: Vec::new(),
            result: Some(*ty),
            effects: AwbcEffectSetId(0),
        });
        let intrinsic =
            crate::awbc::schema::AwbcIntrinsicId(program.intrinsics.len().try_into().unwrap());
        program.intrinsics.push(crate::awbc::schema::AwbcIntrinsic {
            identity: crate::value::RuntimeCallTarget::try_from_label(format!(
                "fixture.dialogue.input{index}"
            ))
            .unwrap(),
            signature,
            revision: 1,
        });
        program.instructions.push(AwbcInstruction::CallIntrinsic {
            dst: Some(AwbcRegisterId(u32::try_from(index + 2).unwrap())),
            intrinsic,
            args: Vec::new(),
        });
    }
    program.functions.push(AwbcFunction {
        definition: crate::plan::RuntimeFunctionDefinitionIdentity::from_accepted_identity(
            *blake3::hash(b"arcweft.test.dialogue-parent.v1\0").as_bytes(),
        ),
        semantic_role: crate::plan::RuntimeFunctionSemanticRole::Ordinary,
        public_id: Some(program.entries[0].public_id),
        kind: AwbcFunctionKind::Flow,
        signature,
        type_context: None,
        input_ownership: Vec::new(),
        frame_layout: layout,
        blocks: AwbcTableRange::new(block.0, 2),
        entry_block: block,
        flags: AwbcFunctionFlags::empty().with(AwbcFunctionFlag::MaySuspend),
    });
    program.instructions.push(AwbcInstruction::LoadConst {
        dst: AwbcRegisterId(1),
        constant: target,
    });
    program.blocks.extend([
        AwbcBlock {
            owner: function,
            instructions: AwbcTableRange::new(
                instruction,
                u32::try_from(capture_types.len() + 1).unwrap(),
            ),
            terminator: AwbcTerminator::Dialogue {
                target: AwbcRegisterId(1),
                content,
                values: Vec::new(),
                effects: Vec::new(),
                line_task_captures: (0..capture_types.len())
                    .map(|i| AwbcRegisterId(u32::try_from(i + 2).unwrap()))
                    .collect(),
                result: crate::awbc::schema::AwbcDialogueResultTarget {
                    ty: result_type,
                    pattern,
                    destination: AwbcRegisterId(0),
                },
                resume,
            },
            safe_point: AwbcSafePointKind::FlowEntry,
            source_map: None,
        },
        AwbcBlock {
            owner: function,
            instructions: AwbcTableRange::new(
                u32::try_from(program.instructions.len()).unwrap(),
                0,
            ),
            terminator: AwbcTerminator::Return { value: None },
            safe_point: AwbcSafePointKind::Dialogue,
            source_map: None,
        },
    ]);
    program.resume_points.push(AwbcResumePoint {
        function,
        block: AwbcBlockId(block.0 + 1),
        frame_layout: layout,
        kind: AwbcSafePointKind::Dialogue,
    });
    program.entries[0].target = crate::awbc::schema::AwbcEntryTarget::Function { function };
    program.functions[0].kind = AwbcFunctionKind::Ordinary;
    program.functions[0].public_id = None;
    program.blocks[program.functions[0].entry_block.index()].safe_point =
        AwbcSafePointKind::CallableBoundary;
    for binding in &mut program.flow_bindings {
        binding.function = function;
    }
    for executable in &mut program.flow_executables {
        executable.function = function;
    }
    program.canonicalize_string_table();
    program
        .verify(Default::default(), Default::default())
        .expect("actual Dialogue parent verifies");
    program
}

fn suspend_fixture_dialogue(executor: &mut AwbcProductStepExecutor, captures: Vec<RuntimeValue>) {
    struct Inputs(std::collections::VecDeque<RuntimeValue>);
    impl crate::awbc::vm::VmHost for Inputs {
        fn call_intrinsic(
            &mut self,
            _: &AwbcProgram,
            _: crate::awbc::schema::AwbcIntrinsicId,
            args: Vec<RuntimeValue>,
            _input_order: &std::sync::Arc<crate::value::RuntimeInputOrder>,
        ) -> Result<Option<RuntimeValue>, crate::awbc::vm::VmError> {
            assert!(args.is_empty());
            Ok(self.0.pop_front())
        }
        fn try_call_pure_helper(
            &mut self,
            _: &AwbcProgram,
            _: crate::awbc::schema::AwbcPureHelperId,
            _: &[RuntimeValue],
        ) -> Result<Option<RuntimeValue>, crate::awbc::vm::VmError> {
            Ok(None)
        }
    }
    let max_instructions = u64::try_from(captures.len() + 2).unwrap();
    let mut host = Inputs(captures.into());
    let context = crate::awbc::vm::VmExecutionContext::for_program(
        executor.program.artifact_fingerprint(),
        executor.program.clone(),
    );
    let output = crate::awbc::vm::step_with_execution_resources(
        &executor.program,
        &mut executor.fiber,
        crate::awbc::vm::VmStepOptions { max_instructions },
        crate::awbc::vm::VmExecutionResources {
            context: Some(&context),
            presentation: Some(&mut executor.presentation),
            actions: Some(&mut executor.actions),
            registry: None,
            reached_flow_presentation: None,
            line_presentation: None,
            presentation_custody: None,
            instruction: None,
        },
        &mut host,
    )
    .unwrap();
    assert!(host.0.is_empty());
    assert!(
        matches!(output.exit, crate::awbc::vm::VmExit::Suspended(_)),
        "{output:?}"
    );
}

fn begin_fixture_dialogue(
    executor: &mut AwbcProductStepExecutor,
    captures: Vec<RuntimeValue>,
) -> crate::runtime_id::DialogueActivationId {
    suspend_fixture_dialogue(executor, captures);
    executor
        .start_dialogue(&mut crate::pure::VmRuntimePureCallBackend::default())
        .expect("the actual pending packet hands off once")
}

fn issue_test_dialogue(
    executor: &mut AwbcProductStepExecutor,
    content: AwbcContentUnitId,
) -> crate::runtime_id::DialogueActivationId {
    let (activation, key, next) = executor
        .prepare_dialogue_activation(executor.facade_fiber.persistent_id, content)
        .unwrap();
    executor.dialogue_occurrences.insert(key, next);
    activation
}

fn create_test_dialogue_fiber(
    executor: &mut AwbcProductStepExecutor,
    activation: crate::runtime_id::DialogueActivationId,
    function: AwbcFunctionId,
) -> FiberState {
    let instance = crate::runtime_id::RuntimeFiberInstanceId::from_allocated(
        executor
            .next_fiber_instance
            .take_next(crate::runtime_id::RuntimeIdNamespace::FiberInstance)
            .unwrap(),
    );
    FiberState::for_function_in_context(
        &executor.program,
        crate::awbc::fiber::AwbcFiberRoot::Function(function),
        function,
        crate::awbc::fiber::FiberCreationContext::new(
            instance,
            executor.runtime_generation.get(),
            executor.fiber.budget.quantum,
            crate::runtime_id::RuntimePresentationBankId::Dialogue { activation },
        ),
    )
    .unwrap()
}

/// These line-task fixtures need a second test fiber from a root fixture whose
/// entire runtime-value graph is unrestricted. Keep the test-only copy proof
/// explicit and reconstruct through the inert snapshot representation.
fn copyable_fixture_fiber(executor: &AwbcProductStepExecutor) -> FiberState {
    executor
        .fiber
        .visit_runtime_values(|value| {
            assert!(
                value.ownership().permits_copy(),
                "fixture fiber must be unrestricted before test reconstruction"
            );
            Ok::<_, std::convert::Infallible>(())
        })
        .expect("copyable test fiber visits cleanly");
    let owner = crate::task::RuntimeProgramOwner::Awbc(executor.program_arc());
    AwbcFiberStateSnapshot::from_live(
        &executor.fiber,
        &mut crate::value::RuntimeRetainedValueAdmission::for_program(
            crate::task::RuntimeProgramOwner::Awbc(executor.program_arc()),
            crate::entry::RuntimeSchemaLimits::engine_default(),
        ),
    )
    .expect("copyable fixture fiber has an inert snapshot")
    .into_live_for_program(&owner)
    .expect("copyable fixture fiber restores")
}

fn commit_test_dialogue_transaction(
    executor: &mut AwbcProductStepExecutor,
    transaction: super::dialogue::ProductDialogueTransaction,
) -> crate::line_task::RuntimeDialogueRegistryCommitReceipt {
    let proof = executor
        .dialogues
        .inspect_commit(&transaction)
        .expect("fixture dialogue transaction is committable");
    executor.dialogues.commit_prepared(transaction, proof)
}

mod actions;
#[path = "tests/context.rs"]
mod context;
mod dialogue_handoff;
mod flow_transfer;
mod presentation;

fn completed_handle_program() -> (
    AwbcProductStepExecutor,
    arcweft_id::runtime_program::RuntimePureProgramId,
    crate::runtime_id::RuntimeLineHandleToken,
) {
    completed_handle_program_with_prefix(false)
}

fn completed_handle_program_with_prefix(
    prefix: bool,
) -> (
    AwbcProductStepExecutor,
    arcweft_id::runtime_program::RuntimePureProgramId,
    crate::runtime_id::RuntimeLineHandleToken,
) {
    let fixture = crate::tests::program_custody::issued_program_handle_with_prefix(prefix);
    let program = if prefix {
        crate::tests::program_custody::awbc_prefixed_handle_program(fixture.program)
    } else {
        crate::tests::program_custody::awbc_handle_program(fixture.program)
    };
    let mut executor = AwbcProductStepExecutor::for_root_arc_with_context_proof(
        program,
        crate::awbc::fiber::AwbcFiberRoot::Program(fixture.program),
        64,
        GenerationId::new(37),
        None,
    )
    .unwrap();
    executor.fiber.status = FiberStatus::Returned;
    executor.fiber.frames.clear();
    let fiber = crate::runtime_id::RuntimePersistentFiberId::from_allocated(
        executor.fiber.instance.get().get(),
    );
    let destination = crate::value::ownership::RuntimeOwnedSlotId::ProgramResult {
        execution: executor.facade_fiber.execution,
        fiber,
    };
    let (value, custody) = crate::tests::program_custody::publish_program_handle(
        fixture.ledger,
        fixture.value,
        destination,
    );
    executor.dialogues = super::dialogue::ProductDialogueStore::from_published(custody);
    executor.fiber.return_summary = Some(crate::value::runtime_value_label(&value));
    executor.fiber.terminal = Some(FiberTerminalValue::Returned(Some(value)));
    executor.need_producers =
        crate::tests::program_custody::pending_program_need(executor.runtime_generation, fiber).0;
    (executor, fixture.program, fixture.token)
}

#[test]
fn program_continuation_accepts_detached_prefix_and_retains_awbc_need_result_context() {
    use crate::program_invocation::RuntimeProgramInput;
    let (executor, id, _) = completed_handle_program_with_prefix(true);
    let mut executor = executor
        .continue_program(
            id,
            vec![
                RuntimeProgramInput::Detached(RuntimeValue::Bool(true)),
                RuntimeProgramInput::PreviousResult,
            ],
        )
        .unwrap();
    assert_eq!(
        executor.facade_fiber.frame.program_owner(),
        &crate::task::RuntimeProgramOwner::Awbc(executor.program_arc()),
        "the public facade retains the actual AWBC executable",
    );
    assert!(
        executor
            .step_with_pure_backend(
                Default::default(),
                Default::default(),
                &mut crate::pure::VmRuntimePureCallBackend::default()
            )
            .output
            .diagnostics
            .is_empty()
    );
    assert!(executor.take_program_result().is_err());

    let program = crate::tests::program_custody::awbc_need_program(id);
    let (registry, need) = crate::tests::program_custody::pending_program_need(
        GenerationId::new(0),
        crate::runtime_id::RuntimePersistentFiberId::from_allocated(1),
    );
    let mut executor = AwbcProductStepExecutor::for_root_arc_with_context_proof(
        program,
        crate::awbc::fiber::AwbcFiberRoot::Program(id),
        64,
        GenerationId::new(0),
        None,
    )
    .unwrap();
    executor.need_producers = registry;
    executor.fiber.status = FiberStatus::Returned;
    executor.fiber.frames.clear();
    executor.fiber.return_summary = Some(crate::value::runtime_value_label(
        &RuntimeValue::NeedHandle(need.clone()),
    ));
    executor.fiber.terminal = Some(FiberTerminalValue::Returned(Some(
        RuntimeValue::NeedHandle(need.clone()),
    )));
    let mut executor = executor
        .continue_program(id, vec![RuntimeProgramInput::PreviousResult])
        .unwrap();
    assert!(
        executor
            .step_with_pure_backend(
                Default::default(),
                Default::default(),
                &mut crate::pure::VmRuntimePureCallBackend::default()
            )
            .output
            .diagnostics
            .is_empty()
    );
    let before = executor.inert_rollback_image().unwrap();
    assert!(matches!(
        executor.take_program_result(),
        Err(crate::value::ownership::RuntimeDetachedValueError::NeedProducerCustodyRequired { .. })
    ));
    assert_eq!(executor.inert_rollback_image().unwrap(), before);
    let mut executor = executor
        .continue_program(id, vec![RuntimeProgramInput::PreviousResult])
        .unwrap();
    assert!(
        executor
            .step_with_pure_backend(
                Default::default(),
                Default::default(),
                &mut crate::pure::VmRuntimePureCallBackend::default()
            )
            .output
            .diagnostics
            .is_empty()
    );
    let Some(FiberTerminalValue::Returned(Some(value))) = &executor.fiber.terminal else {
        panic!("the Need must return")
    };
    assert_eq!(value, &RuntimeValue::NeedHandle(need.clone()));
    assert!(executor.need_producers.launch_for_handle(&need).is_some());
}

#[test]
fn program_continuation_moves_live_handle_with_need_context_and_fresh_awbc_frames() {
    use crate::program_invocation::RuntimeProgramInput;
    let (executor, id, token) = completed_handle_program();
    let owner = crate::task::RuntimeProgramOwner::Awbc(executor.program_arc());
    let needs = executor
        .need_producers
        .inert_rollback_image(&owner)
        .unwrap();
    let execution = executor.facade_fiber.execution;
    let first_frame_frontier = executor.fiber.next_frame_instance;
    let mut executor = executor
        .continue_program(id, vec![RuntimeProgramInput::PreviousResult])
        .unwrap();
    assert_eq!(executor.facade_fiber.execution, execution);
    assert_eq!(executor.runtime_generation, GenerationId::new(37));
    assert_ne!(executor.fiber.next_frame_instance, first_frame_frontier);
    let first_frame = executor.fiber.frames[0].instance;
    assert_eq!(
        executor
            .need_producers
            .inert_rollback_image(&owner)
            .unwrap(),
        needs
    );
    let output = executor.step_with_pure_backend(
        Default::default(),
        Default::default(),
        &mut crate::pure::VmRuntimePureCallBackend::default(),
    );
    assert!(
        output.output.diagnostics.is_empty(),
        "{:?}",
        output.output.diagnostics
    );
    assert!(output.output.requests.line_commands.is_empty());
    assert!(executor.take_program_result().is_err());
    let dispatch = executor
        .need_producers
        .recoverable_dispatches()
        .pop()
        .unwrap();
    let invocation_frontiers = executor.need_producers.invocation_frontiers();
    let launch_frontiers = executor.need_producers.launch_frontiers();
    let image = executor.inert_rollback_image().unwrap();
    let executor = executor.restore_snapshot_owned(image).unwrap();
    let restored = executor
        .need_producers
        .recoverable_dispatches()
        .pop()
        .unwrap();
    assert_eq!(restored.submission, dispatch.submission);
    assert_eq!(restored.publication, dispatch.publication);
    assert!(restored.needs_reensure);
    assert_eq!(
        executor.need_producers.invocation_frontiers(),
        invocation_frontiers
    );
    assert_eq!(executor.need_producers.launch_frontiers(), launch_frontiers);
    let mut executor = executor
        .continue_program(id, vec![RuntimeProgramInput::PreviousResult])
        .unwrap();
    assert_ne!(executor.fiber.frames[0].instance, first_frame);
    let output = executor.step_with_pure_backend(
        Default::default(),
        Default::default(),
        &mut crate::pure::VmRuntimePureCallBackend::default(),
    );
    assert!(
        output.output.diagnostics.is_empty(),
        "{:?}",
        output.output.diagnostics
    );
    let Some(FiberTerminalValue::Returned(Some(value))) = &executor.fiber.terminal else {
        panic!("the retained handle must return")
    };
    assert_eq!(value.affine_line_handles().unwrap()[0].token(), &token);
}

#[test]
fn program_continuation_rejects_duplicate_or_invalid_inputs_with_original_awbc_owner() {
    use crate::program_invocation::{RuntimeProgramContinuationFailure, RuntimeProgramInput};
    let (executor, id, _) = completed_handle_program();
    let before = executor.inert_rollback_image().unwrap();
    let (reason, executor, inputs) = executor
        .continue_program(
            id,
            vec![
                RuntimeProgramInput::PreviousResult,
                RuntimeProgramInput::PreviousResult,
            ],
        )
        .unwrap_err()
        .into_parts();
    assert!(matches!(
        reason,
        RuntimeProgramContinuationFailure::ResultUseCount { count: 2 }
    ));
    assert_eq!(inputs.len(), 2);
    assert_eq!(executor.inert_rollback_image().unwrap(), before);
    let (reason, executor, inputs) = executor
        .continue_program(
            id,
            vec![
                RuntimeProgramInput::Detached(RuntimeValue::Bool(true)),
                RuntimeProgramInput::PreviousResult,
            ],
        )
        .unwrap_err()
        .into_parts();
    assert!(matches!(
        reason,
        RuntimeProgramContinuationFailure::Fiber(
            crate::awbc::fiber::FiberStateError::ArgumentCount { .. }
        )
    ));
    assert_eq!(
        inputs[0],
        RuntimeProgramInput::Detached(RuntimeValue::Bool(true))
    );
    assert_eq!(executor.inert_rollback_image().unwrap(), before);
}

#[test]
fn program_continuation_rolls_back_awbc_context_and_inputs_after_custody_revision_failure() {
    use crate::program_invocation::{RuntimeProgramContinuationFailure, RuntimeProgramInput};
    let (mut executor, id, _) = completed_handle_program_with_prefix(true);
    let custody = std::mem::take(&mut executor.dialogues)
        .into_published()
        .unwrap();
    let custody = crate::tests::program_custody::published_at_final_revision(custody);
    executor.dialogues = super::dialogue::ProductDialogueStore::from_published(custody);
    let before = executor.inert_rollback_image().unwrap();
    let (reason, executor, inputs) = executor
        .continue_program(
            id,
            vec![
                RuntimeProgramInput::Detached(RuntimeValue::Bool(false)),
                RuntimeProgramInput::PreviousResult,
            ],
        )
        .unwrap_err()
        .into_parts();
    assert!(matches!(
        reason,
        RuntimeProgramContinuationFailure::Custody(
            crate::line_task::LineRuntimeError::ActivationTransactionRevisionOverflow
        )
    ));
    assert_eq!(
        inputs,
        vec![
            RuntimeProgramInput::Detached(RuntimeValue::Bool(false)),
            RuntimeProgramInput::PreviousResult
        ]
    );
    assert_eq!(executor.inert_rollback_image().unwrap(), before);
}

#[test]
fn detached_program_result_rejection_retains_awbc_value_and_saved_owner() {
    let fixture = crate::tests::program_custody::issued_program_handle();
    let mut executor = AwbcProductStepExecutor::for_root_arc_with_context_proof(
        crate::tests::program_custody::awbc_handle_program(fixture.program),
        crate::awbc::fiber::AwbcFiberRoot::Program(fixture.program),
        64,
        GenerationId::new(0),
        None,
    )
    .unwrap();
    executor.fiber.status = FiberStatus::Returned;
    executor.fiber.frames.clear();
    let destination = crate::value::ownership::RuntimeOwnedSlotId::ProgramResult {
        execution: executor.facade_fiber.execution,
        fiber: crate::runtime_id::RuntimePersistentFiberId::from_allocated(
            executor.fiber.instance.get().get(),
        ),
    };
    let (value, custody) = crate::tests::program_custody::publish_program_handle(
        fixture.ledger,
        fixture.value,
        destination,
    );
    executor.dialogues = super::dialogue::ProductDialogueStore::from_published(custody);
    executor.fiber.return_summary = Some(crate::value::runtime_value_label(&value));
    executor.fiber.terminal = Some(FiberTerminalValue::Returned(Some(value)));
    assert!(executor.take_program_result().is_err());
    assert!(executor.take_program_result().is_err());
    let saved = executor.inert_rollback_image().unwrap();
    let executor = executor.restore_snapshot_owned(saved.clone()).unwrap();
    let Some(FiberTerminalValue::Returned(Some(value))) = &executor.fiber.terminal else {
        panic!("rejected export must keep its live result")
    };
    assert_eq!(
        value.affine_line_handles().unwrap()[0].token(),
        &fixture.token
    );
    assert_eq!(executor.inert_rollback_image().unwrap(), saved);
}

#[test]
fn empty_fiber_restore_has_no_executable_cursor_or_return_owner() {
    let executor = AwbcProductStepExecutor::for_root_arc_with_context_proof(
        std::sync::Arc::new(AwbcProgram::default()),
        crate::awbc::fiber::AwbcFiberRoot::Empty,
        64,
        GenerationId::new(7),
        None,
    )
    .expect("empty program admits an inert terminal executor");
    executor
        .fiber
        .validate_for_program(&executor.program)
        .unwrap();
    let saved = executor.inert_rollback_image().unwrap();
    let executor = executor.restore_snapshot_owned(saved.clone()).unwrap();
    executor
        .fiber
        .validate_for_program(&executor.program)
        .unwrap();

    let mut forged = saved;
    forged.fiber.status = FiberStatus::Returned;
    forged.fiber.terminal = Some(crate::awbc::fiber::FiberTerminalValue::Returned(Some(
        crate::value::AwbcRuntimeValueSnapshot::Bool(true),
    )));
    let (executor, _) = executor.restore_snapshot_owned(forged).unwrap_err();
    assert_eq!(
        executor.fiber.root,
        crate::awbc::fiber::AwbcFiberRoot::Empty
    );
    executor
        .fiber
        .validate_for_program(&executor.program)
        .unwrap();
}

fn fixture_dialogue_target() -> crate::value::RuntimeOpaqueValue {
    let owner = crate::pattern::RuntimeOpaqueTypeOwner::exact_with(
        crate::value::RuntimeCharacterDialogueProducerId::get(),
        RuntimeSemanticTypeId::from_bytes([0x24; 32]),
        crate::value::RuntimeOpaqueValueClass::Plain,
        crate::value::RuntimeOpaquePersistence::ConstantAndSnapshot,
    );
    crate::value::RuntimeOpaqueValue::new_exact(&owner, RuntimeValue::Unit)
}

fn fixture_bundle_image_handle() -> RuntimeValue {
    let artifact = crate::value::RuntimeBundleAssetArtifactDigest::try_from_bytes([0x32; 32])
        .expect("fixture artifact digest is nonzero");
    let context = crate::value::RuntimeBundleAssetContext::new(GenerationId::new(0), artifact);
    let resource = crate::value::RuntimeBundleAssetResourceId::try_new("asset.bg.room")
        .expect("fixture asset identity is canonical");
    let content = crate::value::RuntimeAssetContentDigest::try_for_bytes(b"image")
        .expect("fixture content digest fits");
    let binding = crate::value::RuntimeBundleAssetBinding::try_new(context, resource, content)
        .expect("fixture asset binding is valid");
    crate::value::RuntimeImageHandleValue::from_binding(binding)
        .into_runtime_value()
        .expect("fixture ImageHandle is standard-owned")
}

fn append_asset_capture_type(program: &mut AwbcProgram) -> AwbcTypeId {
    let image_owner = crate::pattern::runtime_standard_opaque_type(&["ImageHandle"])
        .unwrap()
        .monomorphic_owner()
        .unwrap();
    let producer = AwbcStringId(u32::try_from(program.strings.len()).unwrap());
    program
        .strings
        .push(image_owner.producer().as_str().to_owned());
    let image_type = AwbcTypeId(u32::try_from(program.runtime_types.len()).unwrap());
    program.runtime_types.push(AwbcRuntimeType::new(
        image_owner.semantic_identity(),
        AwbcRuntimeTypeShape::Opaque {
            producer,
            admission: image_owner.admission(),
            value_class: image_owner.value_class(),
            persistence: image_owner.persistence(),
            arguments: Vec::new(),
        },
    ));
    let capture_type = AwbcTypeId(u32::try_from(program.runtime_types.len()).unwrap());
    program.runtime_types.push(AwbcRuntimeType::new(
        crate::pattern::RuntimeCheckedType::Tuple(vec![
            crate::pattern::RuntimeCheckedType::Opaque { owner: image_owner },
        ])
        .semantic_identity_digest(),
        AwbcRuntimeTypeShape::Tuple(vec![image_type]),
    ));
    capture_type
}

fn asset_capture_program() -> (AwbcProgram, AwbcFunctionId) {
    let mut program = actor_look_program();
    let capture_type = append_asset_capture_type(&mut program);
    let signature = AwbcSignatureId(u32::try_from(program.signatures.len()).unwrap());
    program.signatures.push(AwbcSignature {
        params: vec![capture_type],
        result: None,
        effects: AwbcEffectSetId(0),
    });
    let layout = AwbcFrameLayoutId(u32::try_from(program.frame_layouts.len()).unwrap());
    program.frame_layouts.push(AwbcFrameLayout {
        scopes: Vec::new(),
        slots: vec![AwbcFrameSlot {
            name: None,
            ty: capture_type,
            role: AwbcFrameSlotRole::Parameter,
            scope_depth: 0,
        }],
        max_scope_depth: 0,
    });
    let function = AwbcFunctionId(u32::try_from(program.functions.len()).unwrap());
    let block = AwbcBlockId(u32::try_from(program.blocks.len()).unwrap());
    let mut activation_function = program.functions[1].clone();
    activation_function.definition =
        crate::plan::RuntimeFunctionDefinitionIdentity::from_accepted_identity(
            *blake3::hash(b"arcweft.test.asset-capture-activation.v1\0").as_bytes(),
        );
    activation_function.signature = signature;
    activation_function.frame_layout = layout;
    activation_function.blocks = AwbcTableRange::new(block.0, 1);
    activation_function.entry_block = block;
    activation_function.input_ownership = vec![AwbcFunctionInputOwnership::capture(
        manual_awbc_capture_origin("asset-capture"),
        0,
        crate::plan::RuntimeFunctionCaptureMode::Copy,
    )];
    program.functions.push(activation_function);
    program.blocks.push(AwbcBlock {
        owner: function,
        instructions: AwbcTableRange::new(0, 0),
        terminator: AwbcTerminator::Return { value: None },
        safe_point: AwbcSafePointKind::CallableBoundary,
        source_map: None,
    });
    let mut capture_group = program.line_task_groups[0].clone();
    capture_group.activation = function;
    capture_group.handle_sites.clear();
    capture_group.root = crate::awbc::schema::AwbcLineTaskNodeId(1);
    capture_group.nodes = AwbcTableRange::new(1, 1);
    program
        .line_task_nodes
        .push(crate::awbc::schema::AwbcLineTaskNode::Sequence(Vec::new()));
    program.line_task_groups.push(capture_group);
    let mut capture_content = program.content_units[0].clone();
    capture_content.public_id = AwbcStringId(u32::try_from(program.strings.len()).unwrap());
    program.strings.push("content.asset.capture".to_owned());
    capture_content.line_task_group = Some(crate::awbc::schema::AwbcLineTaskGroupId(1));
    program.content_units.push(capture_content);
    program.canonicalize_string_table();
    (program, function)
}

#[test]
fn product_snapshot_visitor_finds_asset_handles_in_dialogue_captures() {
    let (program, _function) = asset_capture_program();
    let mut executor = AwbcProductStepExecutor::for_entry(
        dialogue_parent_program(program, AwbcContentUnitId(1), AwbcTypeId(6)),
        crate::awbc::schema::AwbcEntryId(0),
        64,
    )
    .expect("fixture Product executor starts");
    let activation = begin_fixture_dialogue(
        &mut executor,
        vec![RuntimeValue::Tuple(vec![fixture_bundle_image_handle()])],
    );
    let ProductDialoguePhase::Activating { fiber, .. } = &executor
        .dialogues
        .active_frame_for(&activation)
        .unwrap()
        .phase
    else {
        panic!("the admitted input belongs to its activation frame")
    };
    let receiver = fiber.active_frame().unwrap();
    assert_eq!(
        receiver.register(AwbcRegisterId(0)).unwrap(),
        executor
            .fiber
            .active_frame()
            .unwrap()
            .register(AwbcRegisterId(2))
            .unwrap(),
        "Copy keeps the actual caller input and initializes the actual receiving frame"
    );
    let mut roles = Vec::new();

    executor
        .visit_live_runtime_values(|value| {
            if let Some(role) = crate::value::runtime_bundle_asset_opaque_role(value) {
                roles.push(role);
            }
            Ok::<(), std::convert::Infallible>(())
        })
        .expect("Product snapshot visits every runtime value");

    assert_eq!(
        roles,
        vec![crate::value::RuntimeBundleAssetOpaqueRole::ImageHandle; 2],
        "one value belongs to the caller and one to the receiving frame"
    );
    let inert = executor.inert_rollback_image().unwrap();
    let mut inert_roles = Vec::new();
    inert
        .visit_borrowed_runtime_values(|value| {
            if let Some(role) = crate::value::runtime_bundle_asset_opaque_role(value) {
                inert_roles.push(role);
                crate::value::RuntimeImageHandleValue::try_from_runtime_value(value)
                    .expect("inert catalog inspection uses the same standard-owned codec");
            }
            Ok::<(), std::convert::Infallible>(())
        })
        .expect("inert Product visits dialogue captures before activation");
    assert_eq!(inert_roles, roles);
}

#[test]
fn minimal_return_program_finishes_without_diagnostics() {
    let mut executor = AwbcProductStepExecutor::for_entry(
        return_program(),
        crate::awbc::schema::AwbcEntryId(0),
        64,
    )
    .expect("minimal product AWBC executor starts");

    let result = executor.step(RuntimeStepInput::default(), RuntimeStepOptions::default());

    assert_eq!(result.stop_reason, RuntimeStepStopReason::Done);
    assert!(result.output.diagnostics.is_empty());
    assert!(matches!(result.fiber_status, FlowFiberStatus::Done(_)));
}

#[test]
fn only_explicit_selector_terminal_selects_dialogue_result_for_its_owner() {
    let action = arcweft_interaction_model::input::InputActionId::new("dialogue.cancel.result")
        .expect("valid cancellation action");

    for (terminal, selected) in [
        (
            FiberTerminalValue::DialogueResultSelected(RuntimeValue::String(
                "selected-result".to_owned(),
            )),
            true,
        ),
        (
            FiberTerminalValue::Returned(Some(RuntimeValue::String("implicit-return".to_owned()))),
            false,
        ),
    ] {
        let mut executor = AwbcProductStepExecutor::for_entry(
            mark_selector_program(action.clone()),
            crate::awbc::schema::AwbcEntryId(0),
            64,
        )
        .expect("product executor starts");
        let content_id = AwbcContentUnitId(0);
        let activation = issue_test_dialogue(&mut executor, AwbcContentUnitId(0));
        let view = executor
            .line_task_view(content_id)
            .expect("line-task group view");
        let mut reducer = crate::line_task::LineTaskLiveState::new(&view, activation);
        let no_marks = std::collections::BTreeSet::new();
        crate::line_task::progress_live_line_task_group(
            &view,
            crate::time::LogicalDuration::default(),
            crate::line_task::LineTaskReadyEvents::new(&no_marks),
            &mut reducer,
        )
        .expect("arm line task before cancellation");
        let actions = [action.clone()];
        let cancellation = crate::line_task::cancel_live_line_task_group(
            &view,
            crate::line_task::LineTaskReadyEvents::new(&std::collections::BTreeSet::new())
                .with_input_actions(&actions),
            &mut reducer,
        )
        .expect("matching cancellation action begins close");
        let tag = cancellation
            .1
            .commands
            .iter()
            .find_map(|command| match command {
                crate::line_task::LineTaskCommand::Run { tag, .. } => Some(tag.clone()),
                crate::line_task::LineTaskCommand::Cancel { .. } => None,
            })
            .unwrap_or_else(|| {
                panic!(
                    "cancellation handler is scheduled as joined work: {:?}",
                    cancellation.1.commands
                )
            });
        executor
            .dialogues
            .begin(ActiveDialogue {
                presentation_root: None,
                activation,
                content: content_id,
                target: fixture_dialogue_target(),
                target_type: AwbcTypeId(2),
                line: crate::plan::RuntimeLineId::from_runtime_line_value("line.cancel.result")
                    .expect("line identity"),
                task_inputs: Box::new([]),
                values: Box::new([]),
                effect_callbacks: BTreeMap::new(),
                voice: crate::presentation::RuntimeDialogueVoiceState::Absent,
                result: crate::awbc::schema::AwbcDialogueResultTarget {
                    ty: AwbcTypeId(1),
                    pattern: AwbcPatternId(0),
                    destination: AwbcRegisterId(0),
                },
                phase: ProductDialoguePhase::Reducing { line_task: reducer },
                elapsed_nanos: 0,
                pending_content_events: Vec::new(),
                pending_input_actions: Vec::new(),
                pending_advance: false,
                pending_line_outcomes: Vec::new(),
                pending_activation_host_call: None,
            })
            .expect("active dialogue begins");
        let mut transaction = executor
            .dialogues
            .begin_transaction(&activation)
            .expect("active dialogue transaction");
        transaction
            .line_mut()
            .commit_result(
                AwbcTypeId(1),
                RuntimeValue::String("committed-result".to_owned()),
            )
            .expect("normal dialogue result commits");
        let mut child = copyable_fixture_fiber(&executor);
        child.status = FiberStatus::Returned;
        child.terminal = Some(terminal);
        let expected_tag = tag.clone();
        let batch = super::ProductLineTaskExecutionBatch {
            child_fibers: std::collections::VecDeque::new(),
            existing_child_actions: BTreeMap::new(),
            line_task_activations: Vec::new(),
            line_task_baseline: None,
            line_task_reserved_runs: Vec::new(),
            dialogue_effect_callback_activations: std::collections::BTreeSet::new(),
            next_generation: executor.next_generation,
            next_fiber_instance: executor.next_fiber_instance,
            observations: Vec::new(),
            pure_stats: None,
        };

        executor
            .prepare_owned_line_task_completion(
                &mut transaction,
                content_id,
                tag,
                &mut child,
                false,
                true,
                true,
                batch,
            )
            .expect("joined cancellation work completes");

        match (selected, transaction.line().result()) {
            (
                true,
                crate::line_task::RuntimeDialogueResultState::Selected {
                    ty,
                    value: RuntimeValue::String(value),
                    source,
                },
            ) => {
                assert_eq!(*ty, AwbcTypeId(1));
                assert_eq!(source, &expected_tag);
                assert_eq!(value, "selected-result");
            }
            (
                false,
                crate::line_task::RuntimeDialogueResultState::Committed {
                    ty,
                    value: RuntimeValue::String(value),
                },
            ) => {
                assert_eq!(*ty, AwbcTypeId(1));
                assert_eq!(value, "committed-result");
            }
            other => panic!("unexpected result disposition: {other:?}"),
        }
    }
}

#[test]
fn mark_action_selection_restores_and_cancellation_can_override_it() {
    let cancellation_action =
        arcweft_interaction_model::input::InputActionId::new("dialogue.cancel.mark")
            .expect("valid cancellation action");
    let mark = crate::runtime_id::RuntimeDialogueMarkId::from_zero_based(0).expect("mark identity");
    let mut executor = AwbcProductStepExecutor::for_entry(
        dialogue_parent_program(
            mark_selector_program(cancellation_action.clone()),
            AwbcContentUnitId(0),
            AwbcTypeId(2),
        ),
        crate::awbc::schema::AwbcEntryId(0),
        64,
    )
    .expect("product executor starts");
    let content = AwbcContentUnitId(0);
    let activation = begin_fixture_dialogue(&mut executor, Vec::new());
    let view = executor
        .line_task_view(content)
        .expect("mark line-task view");
    let mut reducer = crate::line_task::LineTaskLiveState::new(&view, activation);
    let no_marks = std::collections::BTreeSet::new();
    crate::line_task::progress_live_line_task_group(
        &view,
        crate::time::LogicalDuration::default(),
        crate::line_task::LineTaskReadyEvents::new(&no_marks),
        &mut reducer,
    )
    .expect("arm mark child");
    let accepted = reducer
        .accept_content_event_kinds(
            &[crate::step::RuntimeDialogueContentEventKind::Mark(mark)],
            |_| true,
        )
        .expect("consume exact mark");
    let activation_commands = crate::line_task::progress_live_line_task_group(
        &view,
        crate::time::LogicalDuration::default(),
        accepted.ready(),
        &mut reducer,
    )
    .expect("start mark action");
    let mark_tag = activation_commands
        .commands
        .into_iter()
        .find_map(|command| match command {
            crate::line_task::LineTaskCommand::Run { tag, .. } => Some(tag),
            crate::line_task::LineTaskCommand::Cancel { .. } => None,
        })
        .expect("joined mark action tag");

    let mut transaction = executor.dialogues.begin_transaction(&activation).unwrap();
    transaction.frame_mut().phase = ProductDialoguePhase::Reducing { line_task: reducer };
    commit_test_dialogue_transaction(&mut executor, transaction);
    let mut transaction = executor
        .dialogues
        .begin_transaction(&activation)
        .expect("active dialogue transaction");
    let mut child = copyable_fixture_fiber(&executor);
    child.status = FiberStatus::Returned;
    child.terminal = Some(FiberTerminalValue::DialogueResultSelected(
        RuntimeValue::String("selected-result".to_owned()),
    ));
    let batch = super::ProductLineTaskExecutionBatch {
        child_fibers: std::collections::VecDeque::new(),
        existing_child_actions: BTreeMap::new(),
        line_task_activations: Vec::new(),
        line_task_baseline: None,
        line_task_reserved_runs: Vec::new(),
        dialogue_effect_callback_activations: std::collections::BTreeSet::new(),
        next_generation: executor.next_generation,
        next_fiber_instance: executor.next_fiber_instance,
        observations: Vec::new(),
        pure_stats: None,
    };
    executor
        .prepare_owned_line_task_completion(
            &mut transaction,
            content,
            mark_tag.clone(),
            &mut child,
            false,
            false,
            true,
            batch,
        )
        .expect("mark action selects its dialogue result");
    assert!(matches!(
        transaction.line().result(),
        crate::line_task::RuntimeDialogueResultState::Selected {
            ty: AwbcTypeId(1),
            value: RuntimeValue::String(value),
            source,
        } if source == &mark_tag && value == "selected-result"
    ));

    commit_test_dialogue_transaction(&mut executor, transaction);
    let snapshot = product_snapshot(&executor);
    let mut restored = AwbcProductStepExecutor::for_entry_arc(
        executor.program_arc(),
        crate::awbc::schema::AwbcEntryId(0),
        64,
    )
    .expect("restore candidate starts against the same AWBC program");
    restored = restored
        .restore_snapshot_owned(snapshot)
        .expect("product snapshot admits the completed AWBC Mark source");
    assert!(matches!(
        restored.dialogues.active_line().expect("restored line").result(),
        crate::line_task::RuntimeDialogueResultState::Selected {
            ty: AwbcTypeId(1),
            value: RuntimeValue::String(value),
            source,
        } if value == "selected-result" && source == &mark_tag
    ));

    let actions = [cancellation_action.clone()];
    let no_marks = std::collections::BTreeSet::new();
    let mut transaction = restored
        .dialogues
        .begin_transaction(&activation)
        .expect("restored mark selection transaction");
    let view = restored
        .line_task_view(content)
        .expect("restored AWBC Mark graph view");
    let cancellation = crate::line_task::cancel_live_line_task_group(
        &view,
        crate::line_task::LineTaskReadyEvents::new(&no_marks).with_input_actions(&actions),
        transaction
            .frame_mut()
            .line_task_mut()
            .expect("live reducer"),
    )
    .expect("cancellation begins after mark selection");
    let cancel_tag = cancellation
        .1
        .commands
        .into_iter()
        .find_map(|command| match command {
            crate::line_task::LineTaskCommand::Run { tag, .. } => Some(tag),
            crate::line_task::LineTaskCommand::Cancel { .. } => None,
        })
        .expect("cancellation handler tag");
    let mut child = copyable_fixture_fiber(&restored);
    child.status = FiberStatus::Returned;
    child.terminal = Some(FiberTerminalValue::DialogueResultSelected(
        RuntimeValue::String("cancelled-result".to_owned()),
    ));
    let batch = super::ProductLineTaskExecutionBatch {
        child_fibers: std::collections::VecDeque::new(),
        existing_child_actions: BTreeMap::new(),
        line_task_activations: Vec::new(),
        line_task_baseline: None,
        line_task_reserved_runs: Vec::new(),
        dialogue_effect_callback_activations: std::collections::BTreeSet::new(),
        next_generation: restored.next_generation,
        next_fiber_instance: restored.next_fiber_instance,
        observations: Vec::new(),
        pure_stats: None,
    };
    restored
        .prepare_owned_line_task_completion(
            &mut transaction,
            content,
            cancel_tag.clone(),
            &mut child,
            false,
            true,
            true,
            batch,
        )
        .expect("cancellation selector supersedes pending mark result");
    assert!(matches!(
        transaction.line().result(),
        crate::line_task::RuntimeDialogueResultState::Selected {
            ty: AwbcTypeId(1),
            value: RuntimeValue::String(value),
            source,
        } if source == &cancel_tag && value == "cancelled-result"
    ));
}

#[test]
fn line_activation_register_defer_commits_captures_and_cursor() {
    let mut program = defer_host_call_program();
    let activation = program.line_task_groups[0].activation;
    let block = program.functions[activation.index()].entry_block;
    let instruction = program.blocks[block.index()].instructions.start as usize;
    let AwbcInstruction::LoadConst { constant, .. } = program.instructions[instruction] else {
        unreachable!("defer fixture starts by materializing its capture")
    };
    let AwbcConstant::String(string) = program.constants[constant.index()] else {
        unreachable!("defer fixture captures a String")
    };
    program.strings[string.index()] = "captured at defer".into();
    program.canonicalize_string_table();
    let mut executor = AwbcProductStepExecutor::for_entry(
        dialogue_parent_program(program, AwbcContentUnitId(0), AwbcTypeId(2)),
        AwbcEntryId(0),
        64,
    )
    .expect("line-root defer executor starts");
    let activation_id = begin_fixture_dialogue(&mut executor, Vec::new());
    let mut transaction = executor
        .dialogues
        .begin_transaction(&activation_id)
        .expect("line activation transaction");
    let mut pure_backend = crate::pure::VmRuntimePureCallBackend::default();

    executor
        .step_dialogue_activation(&mut transaction, &mut pure_backend)
        .expect("line activation materializes the capture");
    executor
        .step_dialogue_activation(&mut transaction, &mut pure_backend)
        .expect("line-root defer registration executes");

    let ProductDialoguePhase::Activating { fiber, .. } = &transaction.frame().phase else {
        panic!("activation remains in its running phase");
    };
    assert_eq!(fiber.cursor.instruction_offset, 2);
    assert_eq!(
        fiber.active_frame().unwrap().registers[0].as_ref().cloned(),
        None,
        "a reached RegisterDefer transfers its capture out of the source register"
    );
    let [registration] = transaction.line().deferred_registrations() else {
        panic!("one reached statement creates one line-root registration");
    };
    assert_eq!(registration.site().index(), 0);
    assert_eq!(
        registration.outcome_filter(),
        crate::line_task::RuntimeDeferOutcomeFilter::Always
    );
    assert_eq!(
        registration.captures(),
        [RuntimeValue::String("captured at defer".to_owned())]
    );
}

#[test]
fn init_out_unwinds_reached_scope_defer_before_reveal_and_skips_tail() {
    let program = init_scope_defer_host_call_program();
    let mut executor = AwbcProductStepExecutor::for_entry(
        dialogue_parent_program(program, AwbcContentUnitId(0), AwbcTypeId(2)),
        AwbcEntryId(0),
        64,
    )
    .expect("Init scope-defer executor starts");
    let activation = begin_fixture_dialogue(
        &mut executor,
        vec![RuntimeValue::String("before host result".to_owned())],
    );
    let mut transaction = executor.dialogues.begin_transaction(&activation).unwrap();
    transaction.frame_mut().voice = crate::presentation::RuntimeDialogueVoiceState::Ready(
        crate::presentation::RuntimeVoiceSessionId::try_new("init.voice").unwrap(),
    );
    commit_test_dialogue_transaction(&mut executor, transaction);
    fn activation_step(
        executor: &mut AwbcProductStepExecutor,
        activation: &crate::runtime_id::DialogueActivationId,
        mut host_results: Vec<RuntimeHostCallResult>,
        backend: &mut crate::pure::VmRuntimePureCallBackend,
    ) -> (
        crate::awbc::product_step::line::ProductActivationProgress,
        crate::step::RuntimeStepOutput,
    ) {
        let mut transaction = executor
            .dialogues
            .begin_transaction(activation)
            .expect("activation transaction");
        let cursor = match &transaction.frame().phase {
            ProductDialoguePhase::Activating { fiber, .. } => fiber.cursor,
            _ => panic!("activation transaction has left its running phase"),
        };
        let before_issue = executor.next_host_call_sequence;
        let mut progress = executor
            .step_dialogue_activation_with_host_results(
                &mut transaction,
                &mut host_results,
                backend,
                &mut super::ProductStepBudgets::default(),
            )
            .unwrap_or_else(|error| panic!("activation step at {cursor:?} failed: {error:?}"));
        assert_eq!(executor.next_host_call_sequence, before_issue);
        if let Some(ticket) = progress.host_result_take.take() {
            executor.commit_activation_host_result(&mut transaction, &mut host_results, ticket);
        }
        let host_request = progress.host_call.take().map(|call| {
            assert!(executor.dialogues.inspect_commit(&transaction).is_ok());
            executor
                .commit_activation_host_call(&mut transaction, call)
                .unwrap()
        });
        let receipt = commit_test_dialogue_transaction(executor, transaction);
        let mut output = crate::step::RuntimeStepOutput::default();
        if let Some(batch) = progress.execution.take() {
            executor.commit_line_task_commands(batch, &mut output);
        }
        output.requests.host_calls.extend(host_request);
        output
            .requests
            .line_commands
            .extend(receipt.into_line().into_commands());
        (progress, output)
    }

    let mut backend = crate::pure::VmRuntimePureCallBackend::default();
    let (host_progress, host_output) =
        activation_step(&mut executor, &activation, Vec::new(), &mut backend);
    assert_eq!(host_output.requests.host_calls.len(), 1);
    assert!(!host_progress.progressed);
    assert_eq!(
        host_progress.executed_ops, 1,
        "the issued host-call instruction is charged"
    );
    assert!(
        !executor.dialogues.has_internal_work(false),
        "the typed host result remains an external wait"
    );
    let host_id = host_output.requests.host_calls[0].id.clone();

    let snapshot = product_snapshot(&executor);
    let save = AwbcProductExecutorSaveSnapshot::from_live(&snapshot, executor.admitted_program())
        .expect("suspended activation host call is saveable");
    let restored_snapshot = save
        .into_live_for_program(executor.admitted_program())
        .expect("suspended activation host call decodes");
    executor = executor
        .restore_snapshot_owned(restored_snapshot)
        .expect("activation host call restores with its suspended fiber");

    let (_, repeated_output) =
        activation_step(&mut executor, &activation, Vec::new(), &mut backend);
    assert_eq!(repeated_output.requests.host_calls[0].id, host_id);
    assert_eq!(
        repeated_output.requests.host_calls[0].submission().handle(),
        host_output.requests.host_calls[0].submission().handle(),
        "polling an activation reuses its original issued task"
    );
    assert_eq!(executor.need_producers.task_admissions().count(), 1);

    let (resumed, resumed_output) = activation_step(
        &mut executor,
        &activation,
        vec![RuntimeHostCallResult {
            id: host_id,
            outcome: Ok(RuntimePayload(RuntimeValue::String(
                "captured from Init".to_owned(),
            ))),
        }],
        &mut backend,
    );
    assert!(resumed.progressed);
    assert!(resumed_output.requests.host_calls.is_empty());

    activation_step(&mut executor, &activation, Vec::new(), &mut backend); // EnterScope
    activation_step(&mut executor, &activation, Vec::new(), &mut backend); // Copy effect field
    activation_step(&mut executor, &activation, Vec::new(), &mut backend); // Copy effect message
    let (effect_progress, effect_output) =
        activation_step(&mut executor, &activation, Vec::new(), &mut backend); // EvaluatedEffect
    assert!(effect_progress.progressed);
    assert_eq!(
        effect_output.effects.line,
        [crate::effect::LineEffectRequest::Log(
            crate::effect::RuntimeLog {
                level: "info".to_owned(),
                message: "captured from Init".to_owned(),
                fields: vec![crate::effect::RuntimeField {
                    name: "source".to_owned(),
                    value: "captured from Init".to_owned(),
                }],
            }
        )]
    );
    activation_step(&mut executor, &activation, Vec::new(), &mut backend); // VoiceHandle
    activation_step(&mut executor, &activation, Vec::new(), &mut backend); // RegisterDefer
    let (deferred_id, voice_token) = {
        let transaction = executor
            .dialogues
            .begin_transaction(&activation)
            .expect("registered scope transaction");
        let ProductDialoguePhase::Activating { fiber, .. } = &transaction.frame().phase else {
            panic!("Init remains in activation before out");
        };
        let scope = fiber
            .active_frame()
            .expect("activation frame")
            .scopes
            .last()
            .expect("lexical Init scope is active");
        let [registration] = scope.deferred.defers.as_slice() else {
            panic!("one reached CurrentScope statement registers one defer");
        };
        assert_eq!(registration.site.index(), 0);
        assert_eq!(
            registration.captures[0],
            RuntimeValue::String("captured from Init".to_owned())
        );
        let voice_value = &registration.captures[1];
        assert!(matches!(voice_value, RuntimeValue::Opaque(_)));
        let token = crate::line_task::RuntimeLineHandleLedger::token_from_value(voice_value)
            .expect("captured voice handle token");
        assert!(fiber.active_frame().expect("activation frame").registers[2].is_vacant());
        assert_eq!(
            transaction
                .line()
                .ledger()
                .lease(&token)
                .expect("captured voice lease")
                .owner(),
            &crate::line_task::RuntimeHandleOwnerSlot::ScopedDefer(registration.id)
        );
        let result = (registration.id, token);
        executor
            .dialogues
            .restore_transaction(transaction)
            .expect("inspection restores the active dialogue owner");
        result
    };

    let save = AwbcProductExecutorSaveSnapshot::from_live(
        &product_snapshot(&executor),
        executor.admitted_program(),
    )
    .expect("reached lexical defer packet is saveable");
    let restored_snapshot = save
        .into_live_for_program(executor.admitted_program())
        .expect("reached lexical defer packet decodes");
    executor = executor
        .restore_snapshot_owned(restored_snapshot)
        .expect("lexical scope and defer packet restore together");
    {
        let transaction = executor
            .dialogues
            .begin_transaction(&activation)
            .expect("restored affine capture transaction");
        assert_eq!(
            transaction
                .line()
                .ledger()
                .lease(&voice_token)
                .expect("restored voice lease")
                .owner(),
            &crate::line_task::RuntimeHandleOwnerSlot::ScopedDefer(deferred_id)
        );
        executor
            .dialogues
            .restore_transaction(transaction)
            .expect("restored lease inspection returns the active dialogue owner");
    }

    activation_step(&mut executor, &activation, Vec::new(), &mut backend); // LoadConst Unit
    activation_step(&mut executor, &activation, Vec::new(), &mut backend); // CommitDialogueResult
    {
        let transaction = executor
            .dialogues
            .begin_transaction(&activation)
            .expect("staged result transaction");
        assert!(matches!(
            transaction.line().result(),
            crate::line_task::RuntimeDialogueResultState::Committed {
                ty: AwbcTypeId(0),
                value: RuntimeValue::Unit,
            }
        ));
        assert!(matches!(
            transaction.frame().phase,
            ProductDialoguePhase::Activating { .. }
        ));
        executor
            .dialogues
            .restore_transaction(transaction)
            .expect("result inspection returns the active dialogue owner");
    }

    let (cleanup, cleanup_output) =
        activation_step(&mut executor, &activation, Vec::new(), &mut backend);
    assert!(cleanup.progressed);
    assert!(cleanup.presented.is_none());
    assert!(cleanup_output.requests.line_commands.is_empty());
    assert_eq!(executor.child_fibers.len(), 1);
    {
        let transaction = executor
            .dialogues
            .begin_transaction(&activation)
            .expect("cleanup is waiting for its defer child");
        assert!(matches!(
            transaction.line().result(),
            crate::line_task::RuntimeDialogueResultState::Committed { .. }
        ));
        assert!(matches!(
            transaction.frame().phase,
            ProductDialoguePhase::Activating { .. }
        ));
        executor
            .dialogues
            .restore_transaction(transaction)
            .expect("cleanup inspection returns the active dialogue owner");
    }

    let mut release = None;
    for _ in 0..4 {
        if executor.child_fibers.is_empty() {
            break;
        }
        let mut child_output = crate::step::RuntimeStepOutput::default();
        assert!(executor.step_next_child(
            &mut child_output,
            &mut backend,
            &mut RuntimeStepInput::default(),
            &mut Vec::new(),
        ));
        for command in child_output.requests.line_commands {
            if let crate::presentation::RuntimeLineHostCommand::Voice(
                crate::presentation::RuntimeVoiceCommand::ReleaseDialogueVoice {
                    command,
                    handle,
                    ..
                },
            ) = command
            {
                release = Some((command, handle));
            }
        }
    }
    assert!(executor.child_fibers.is_empty());
    let (command, handle) = release.expect("defer child drop requests voice release");
    assert_eq!(handle, voice_token);
    {
        let mut transaction = executor
            .dialogues
            .begin_transaction(&activation)
            .expect("voice release outcome transaction");
        transaction.frame_mut().pending_line_outcomes.push(
            crate::presentation::RuntimeLineHostOutcome::Voice(
                crate::presentation::RuntimeVoiceCommandOutcome::Released { command, handle },
            ),
        );
        commit_test_dialogue_transaction(&mut executor, transaction);
    }
    let (released, _) = activation_step(&mut executor, &activation, Vec::new(), &mut backend);
    assert!(released.progressed);

    let (popped, _) = activation_step(&mut executor, &activation, Vec::new(), &mut backend);
    assert!(popped.progressed);
    assert!(popped.presented.is_none());
    let (revealed, _) = activation_step(&mut executor, &activation, Vec::new(), &mut backend);
    assert!(revealed.progressed);
    assert!(revealed.presented.is_some());
    let transaction = executor
        .dialogues
        .begin_transaction(&activation)
        .expect("revealed dialogue transaction");
    assert!(matches!(
        transaction.frame().phase,
        ProductDialoguePhase::Reducing { .. }
    ));
    assert!(transaction.line().deferred_registrations().is_empty());
    executor
        .dialogues
        .restore_transaction(transaction)
        .expect("revealed dialogue inspection returns the active owner");
}

fn registered_root_defer_executor(
    program: AwbcProgram,
) -> (
    AwbcProductStepExecutor,
    crate::runtime_id::DialogueActivationId,
    crate::pure::VmRuntimePureCallBackend,
) {
    let mut executor = AwbcProductStepExecutor::for_entry(
        dialogue_parent_program(program, AwbcContentUnitId(0), AwbcTypeId(2)),
        AwbcEntryId(0),
        64,
    )
    .expect("deferred host-call executor starts");
    let activation = begin_fixture_dialogue(&mut executor, Vec::new());

    let mut transaction = executor
        .dialogues
        .begin_transaction(&activation)
        .expect("activation transaction");
    let mut backend = crate::pure::VmRuntimePureCallBackend::default();
    for _ in 0..6 {
        executor
            .step_dialogue_activation(&mut transaction, &mut backend)
            .expect("activation reaches one defer instruction");
    }
    assert_eq!(transaction.line().deferred_registrations().len(), 3);
    commit_test_dialogue_transaction(&mut executor, transaction);

    (executor, activation, backend)
}

fn prepare_root_defer_child(
    executor: &mut AwbcProductStepExecutor,
    activation: &crate::runtime_id::DialogueActivationId,
) -> (
    bool,
    Option<(
        crate::runtime_id::RuntimeDeferRegistrationId,
        crate::runtime_id::RuntimeDeferSiteId,
    )>,
) {
    let mut transaction = executor
        .dialogues
        .begin_transaction(activation)
        .expect("deferred activation transaction");
    let mut batch = super::ProductLineTaskExecutionBatch {
        child_fibers: std::collections::VecDeque::new(),
        existing_child_actions: BTreeMap::new(),
        line_task_activations: Vec::new(),
        line_task_baseline: None,
        line_task_reserved_runs: Vec::new(),
        dialogue_effect_callback_activations: executor.dialogue_effect_callback_activations.clone(),
        next_generation: executor.next_generation,
        next_fiber_instance: executor.next_fiber_instance,
        observations: Vec::new(),
        pure_stats: None,
    };
    let progressed = executor
        .prepare_next_deferred_child(
            &mut transaction,
            crate::line_task::ScopeExit::Completed,
            &mut batch,
        )
        .expect("next defer transition prepares");
    let inflight = transaction.line().deferred_inflight();
    let receipt = commit_test_dialogue_transaction(executor, transaction);
    let mut output = crate::step::RuntimeStepOutput::default();
    executor.commit_line_task_commands(batch, &mut output);
    assert!(output.requests.line_commands.is_empty());
    assert!(receipt.into_line().into_commands().is_empty());
    (progressed, inflight)
}

#[test]
fn line_root_defer_children_run_lifo_filter_outcomes_and_resume_host_calls() {
    let (mut executor, activation, mut backend) =
        registered_root_defer_executor(defer_host_call_program());

    fn run_deferred_host_call(
        executor: &mut AwbcProductStepExecutor,
        activation: &crate::runtime_id::DialogueActivationId,
        backend: &mut crate::pure::VmRuntimePureCallBackend,
        expected_capture: &str,
    ) {
        let mut output = crate::step::RuntimeStepOutput::default();
        assert!(executor.step_next_child(
            &mut output,
            backend,
            &mut RuntimeStepInput::default(),
            &mut Vec::new(),
        ));
        let [request] = output.requests.host_calls.as_slice() else {
            panic!("deferred body emits its captured host call before suspending");
        };
        assert_eq!(
            request.args(),
            [RuntimePayload(RuntimeValue::String(
                expected_capture.to_owned()
            ))]
        );
        let mut unpaired = product_snapshot(executor);
        unpaired.child_fibers[0].owner = super::AwbcProductChildFiberOwnerSnapshot::Independent;
        let rejected =
            AwbcProductStepExecutor::for_entry_arc(executor.program_arc(), AwbcEntryId(0), 64)
                .expect("unpaired restore candidate starts");
        assert!(rejected.restore_snapshot_owned(unpaired).is_err());

        let save = AwbcProductExecutorSaveSnapshot::from_live(
            &product_snapshot(executor),
            executor.admitted_program(),
        )
        .expect("inflight defer saves with its child packet");
        let restored_snapshot = save
            .into_live_for_program(executor.admitted_program())
            .expect("inflight defer snapshot decodes");
        let mut restored =
            AwbcProductStepExecutor::for_entry_arc(executor.program_arc(), AwbcEntryId(0), 64)
                .expect("paired restore candidate starts");
        restored = restored
            .restore_snapshot_owned(restored_snapshot)
            .expect("inflight defer restores only with its exact child owner");
        *executor = restored;

        let result = RuntimeHostCallResult {
            id: request.id.clone(),
            outcome: Ok(RuntimePayload(RuntimeValue::Unit)),
        };
        let mut output = crate::step::RuntimeStepOutput::default();
        assert!(executor.step_next_child(
            &mut output,
            backend,
            &mut RuntimeStepInput {
                host_call_results: vec![result],
                ..RuntimeStepInput::default()
            },
            &mut Vec::new(),
        ));
        assert!(output.requests.host_calls.is_empty());
        for _ in 0..4 {
            if executor.child_fibers.is_empty() {
                break;
            }
            let mut followup = crate::step::RuntimeStepOutput::default();
            assert!(executor.step_next_child(
                &mut followup,
                backend,
                &mut RuntimeStepInput::default(),
                &mut Vec::new(),
            ));
            assert!(followup.requests.host_calls.is_empty());
        }
        assert!(executor.child_fibers.is_empty());
        let transaction = executor
            .dialogues
            .begin_transaction(activation)
            .expect("completed child activation transaction");
        assert_eq!(transaction.line().deferred_inflight(), None);
        executor
            .dialogues
            .restore_transaction(transaction)
            .expect("completed child inspection restores its activation");
    }

    let (progressed, inflight) = prepare_root_defer_child(&mut executor, &activation);
    assert!(progressed);
    assert_eq!(inflight.map(|(_, site)| site.index()), Some(2));
    run_deferred_host_call(&mut executor, &activation, &mut backend, "last");

    let (progressed, inflight) = prepare_root_defer_child(&mut executor, &activation);
    assert!(progressed);
    assert_eq!(
        inflight, None,
        "the Failed-only middle registration is skipped"
    );

    let (progressed, inflight) = prepare_root_defer_child(&mut executor, &activation);
    assert!(progressed);
    assert_eq!(inflight.map(|(_, site)| site.index()), Some(0));
    run_deferred_host_call(&mut executor, &activation, &mut backend, "first");

    assert!(executor.child_fibers.is_empty());
    let transaction = executor
        .dialogues
        .begin_transaction(&activation)
        .expect("all line-root defer children leave the activation available");
    assert!(transaction.line().deferred_registrations().is_empty());
    assert_eq!(transaction.line().deferred_inflight(), None);
    let ProductDialoguePhase::Activating { fiber, .. } = &transaction.frame().phase else {
        panic!("the unstepped activation return remains in its running phase");
    };
    assert_eq!(
        fiber.cursor,
        crate::awbc::fiber::FiberCursor {
            function: AwbcFunctionId(1),
            block: AwbcBlockId(1),
            instruction_offset: 6,
        },
        "line-root defers finish before the activation return instruction"
    );
    executor
        .dialogues
        .restore_transaction(transaction)
        .expect("final defer inspection restores the activation owner");
}

#[test]
fn product_dialogue_failure_commits_abandoned_before_trapping_parent() {
    let mut executor = AwbcProductStepExecutor::for_entry(
        return_program(),
        crate::awbc::schema::AwbcEntryId(0),
        64,
    )
    .expect("product executor starts");
    let activation = issue_test_dialogue(&mut executor, AwbcContentUnitId(0));
    executor
        .dialogues
        .begin(ActiveDialogue {
            presentation_root: None,
            activation,
            content: AwbcContentUnitId(0),
            target: fixture_dialogue_target(),
            target_type: AwbcTypeId(0),
            line: crate::plan::RuntimeLineId::from_runtime_line_value("line.fixture")
                .expect("fixture line identity"),
            task_inputs: Box::new([]),
            values: Box::new([]),
            effect_callbacks: BTreeMap::new(),
            voice: crate::presentation::RuntimeDialogueVoiceState::Absent,
            result: crate::awbc::schema::AwbcDialogueResultTarget {
                ty: AwbcTypeId(0),
                pattern: AwbcPatternId(0),
                destination: AwbcRegisterId(0),
            },
            phase: ProductDialoguePhase::Activating {
                fiber: copyable_fixture_fiber(&executor),
                pending: None,
            },
            elapsed_nanos: 0,
            pending_content_events: Vec::new(),
            pending_input_actions: Vec::new(),
            pending_advance: false,
            pending_line_outcomes: Vec::new(),
            pending_activation_host_call: None,
        })
        .expect("fixture activation begins");
    let transaction = executor
        .dialogues
        .begin_transaction(&activation)
        .expect("fixture activation transaction");
    let mut output = crate::step::RuntimeStepOutput::default();

    assert!(executor.begin_product_dialogue_failure(
        transaction,
        ProductStepError::Internal("fixture activation failure".to_owned()),
        &mut output,
    ));

    assert!(executor.dialogues.active_frame().is_none());
    assert_eq!(executor.fiber.status, FiberStatus::Trapped);
    let Some(FiberTerminalValue::Trapped(trap)) = &executor.fiber.terminal else {
        panic!("the activation must trap its parent");
    };
    assert_eq!(trap.code, AwbcTrapCode::InternalInvariant);
    assert!(output.requests.line_commands.is_empty());
    let [diagnostic] = output.diagnostics.as_slice() else {
        panic!("expected one terminal failure: {:?}", output.diagnostics);
    };
    assert_eq!(diagnostic.trap_code(), Some(trap.code));
}

#[test]
fn product_dialogue_failure_cancels_joined_child_before_abandoning() {
    let mut executor = AwbcProductStepExecutor::for_entry(
        return_program(),
        crate::awbc::schema::AwbcEntryId(0),
        64,
    )
    .expect("product executor starts");
    let program = std::sync::Arc::make_mut(&mut executor.program.program);
    program.content_units.push(AwbcContentUnit {
        public_id: AwbcStringId(0),
        template: crate::runtime_id::RuntimeDialogueContentTemplateId::from_zero_based(0)
            .expect("template identity"),
        marks: Vec::new(),
        effect_site_count: 0,
        line_task_group: Some(crate::awbc::schema::AwbcLineTaskGroupId(0)),
        display: None,
        source: None,
        resources: Vec::new(),
    });
    program
        .line_task_nodes
        .push(crate::awbc::schema::AwbcLineTaskNode::Action(
            AwbcFunctionId(0),
        ));
    program
        .line_task_groups
        .push(crate::awbc::schema::AwbcLineTaskGroup {
            shared_inputs: Vec::new(),
            activation: AwbcFunctionId(0),
            result_type: AwbcTypeId(0),
            handle_sites: Vec::new(),
            root: crate::awbc::schema::AwbcLineTaskNodeId(0),
            nodes: AwbcTableRange::new(0, 1),
            cancel_handlers: Vec::new(),
            cleanup_completed: None,
            cleanup_cancelled: None,
            cleanup_failed: None,
            cleanup: crate::awbc::schema::AwbcLineCleanupPolicy {
                child_tasks: crate::awbc::schema::AwbcChildCleanup::CancelAndJoin,
                presentation: crate::awbc::schema::AwbcPresentationCleanup::DropRegistered,
                audio: crate::awbc::schema::AwbcAudioCleanup::StopRegistered,
            },
        });
    issue_test_dialogue(&mut executor, AwbcContentUnitId(0));
    let activation = issue_test_dialogue(&mut executor, AwbcContentUnitId(0));
    let (live, tag, policy) = {
        let view = executor
            .line_task_view(AwbcContentUnitId(0))
            .expect("line-task view");
        let mut live = crate::line_task::LineTaskLiveState::new(&view, activation);
        let activation_batch = crate::line_task::progress_live_line_task_group(
            &view,
            crate::time::LogicalDuration::default(),
            crate::line_task::LineTaskReadyEvents::new(&std::collections::BTreeSet::new()),
            &mut live,
        )
        .expect("activate action");
        let [crate::line_task::LineTaskCommand::Run { tag, policy }] =
            activation_batch.commands.as_slice()
        else {
            panic!("fixture must start one joined child")
        };
        (live, tag.clone(), *policy)
    };
    executor
        .dialogues
        .begin(ActiveDialogue {
            presentation_root: None,
            activation,
            content: AwbcContentUnitId(0),
            target: fixture_dialogue_target(),
            target_type: AwbcTypeId(0),
            line: crate::plan::RuntimeLineId::from_runtime_line_value("line.fixture")
                .expect("line"),
            task_inputs: Box::new([]),
            values: Box::new([]),
            effect_callbacks: BTreeMap::new(),
            voice: crate::presentation::RuntimeDialogueVoiceState::Absent,
            result: crate::awbc::schema::AwbcDialogueResultTarget {
                ty: AwbcTypeId(0),
                pattern: AwbcPatternId(0),
                destination: AwbcRegisterId(0),
            },
            phase: ProductDialoguePhase::Reducing { line_task: live },
            elapsed_nanos: 0,
            pending_content_events: Vec::new(),
            pending_input_actions: Vec::new(),
            pending_advance: false,
            pending_line_outcomes: Vec::new(),
            pending_activation_host_call: None,
        })
        .expect("activation begins");
    let child_fiber = create_test_dialogue_fiber(&mut executor, activation, AwbcFunctionId(0));
    executor.child_fibers.push_back(ProductChildFiber {
        owner: ProductChildFiberOwner::LineTask {
            content: AwbcContentUnitId(0),
            tag,
            policy,
            phase: ProductLineTaskFiberPhase::Active,
        },
        fiber: child_fiber,
        runtime_generation: executor.runtime_generation,
        pending_host_call: None,
        pending_line_operation: None,
    });
    let transaction = executor
        .dialogues
        .begin_transaction(&activation)
        .expect("failure transaction");
    let mut output = crate::step::RuntimeStepOutput::default();

    assert!(executor.begin_product_dialogue_failure(
        transaction,
        ProductStepError::Internal("joined child failure".to_owned()),
        &mut output,
    ));
    assert!(executor.child_fibers.is_empty());
    assert!(executor.dialogues.active_frame().is_none());
    assert_eq!(executor.fiber.status, FiberStatus::Trapped);
}

#[test]
fn save_snapshot_preserves_queued_progress_publications() {
    let mut executor = AwbcProductStepExecutor::for_entry(return_program(), AwbcEntryId(0), 64)
        .expect("product executor starts");
    let submission = executor
        .need_producers
        .ensure_task(crate::tests::task_spec(
            crate::task::TaskOutcomeContract::new(crate::pattern::RuntimeCheckedType::String),
            crate::task::HostTaskRequest::custom("fixture", "snapshot", []),
        ))
        .unwrap();
    let event = TaskEvent {
        correlation: submission.handle().correlation,
        cursor: crate::task::TaskPublicationCursor {
            logical_epoch: LogicalEpoch(7),
            sequence: TaskSequence(1),
        },
        kind: TaskEventKind::Progress(Progress::new(0.25).expect("fixture Progress is valid")),
    };
    let mut output = crate::step::RuntimeStepOutput::default();
    let expected: super::AwbcProductTaskEventSaveSnapshot = TaskEvent {
        correlation: event.correlation,
        cursor: event.cursor,
        kind: TaskEventKind::Progress(Progress::new(0.25).unwrap()),
    };
    executor.latch_task_events(vec![event], &mut output);
    assert!(output.diagnostics.is_empty());

    let saved = AwbcProductExecutorSaveSnapshot::from_live(
        &product_snapshot(&executor),
        executor.admitted_program(),
    )
    .expect("queued Progress snapshots");
    let restored = saved
        .into_live_for_program(executor.admitted_program())
        .expect("queued Progress restores");

    assert_eq!(
        restored.queued_task_events,
        std::collections::VecDeque::from([expected])
    );
}

#[test]
fn queued_ready_restore_requires_the_exact_admitted_outcome_and_correlation() {
    let mut executor = AwbcProductStepExecutor::for_entry(return_program(), AwbcEntryId(0), 64)
        .expect("product executor starts");
    let submission = executor
        .need_producers
        .ensure_task(crate::tests::task_spec(
            crate::task::TaskOutcomeContract::new(crate::pattern::RuntimeCheckedType::String),
            crate::task::HostTaskRequest::custom("fixture", "queued-ready", []),
        ))
        .unwrap();
    let event = TaskEvent {
        correlation: submission.handle().correlation,
        cursor: crate::task::TaskPublicationCursor {
            logical_epoch: LogicalEpoch(7),
            sequence: TaskSequence(1),
        },
        kind: TaskEventKind::Ready(RuntimeValue::String("retained".to_owned()).into()),
    };
    let expected = super::AwbcProductTaskEventSaveSnapshot {
        correlation: event.correlation,
        cursor: event.cursor,
        kind: TaskEventKind::Ready(crate::value::AwbcRuntimeValueSnapshot::String(
            "retained".into(),
        )),
    };
    let mut output = crate::step::RuntimeStepOutput::default();
    executor.latch_task_events(vec![event], &mut output);
    assert!(output.diagnostics.is_empty());
    let saved = AwbcProductExecutorSaveSnapshot::from_live(
        &product_snapshot(&executor),
        executor.admitted_program(),
    )
    .expect("queued Ready snapshots");
    let before = serde_json::to_vec(&saved).unwrap();
    assert_eq!(
        serde_json::from_slice::<AwbcProductExecutorSaveSnapshot>(&before).unwrap(),
        saved
    );
    let mut wire = serde_json::to_value(&saved).unwrap();
    let row = wire["task_publications"][0].clone();
    wire["task_publications"].as_array_mut().unwrap().push(row);
    assert!(serde_json::from_value::<AwbcProductExecutorSaveSnapshot>(wire.clone()).is_err());
    wire["task_publications"] = serde_json::json!({});
    assert!(serde_json::from_value::<AwbcProductExecutorSaveSnapshot>(wire).is_err());
    let restored = saved
        .clone()
        .into_live_for_program(executor.admitted_program())
        .unwrap();
    assert_eq!(
        restored.queued_task_events,
        std::collections::VecDeque::from([expected])
    );

    for edit in 0..4 {
        let mut forged = saved.clone();
        match edit {
            0 => {
                forged.queued_task_events.front_mut().unwrap().kind =
                    super::AwbcProductTaskEventKindSaveSnapshot::Ready(
                        crate::value::AwbcRuntimeValueSnapshot::Bool(true),
                    );
            }
            1 => {
                forged
                    .queued_task_events
                    .front_mut()
                    .unwrap()
                    .correlation
                    .generation = GenerationId::new(999);
            }
            2 => forged.need_producers.task_admissions.clear(),
            _ => {
                let row = forged.need_producers.task_admissions[0].clone();
                forged.need_producers.task_admissions.push(row);
            }
        }
        assert!(
            forged
                .into_live_for_program(executor.admitted_program())
                .is_err(),
            "queued Ready edit {edit} must reject before publishing a live snapshot"
        );
        assert_eq!(
            serde_json::to_vec(
                &AwbcProductExecutorSaveSnapshot::from_live(
                    &product_snapshot(&executor),
                    executor.admitted_program()
                )
                .unwrap()
            )
            .unwrap(),
            before,
            "failed candidate restore leaves the live executor unchanged"
        );
    }
}

#[test]
fn inert_save_binding_defers_frame_admission_to_owned_restore() {
    use crate::executor::{ArcweftRuntimeExecutor, ArcweftRuntimeExecutorSnapshot};

    let executor = ArcweftRuntimeExecutor::from_awbc_product(return_program(), AwbcEntryId(0))
        .expect("the original program is admitted");
    let owner = executor.program_owner();
    let before = executor
        .snapshot()
        .expect("the original executor snapshots");
    let ArcweftRuntimeExecutorSnapshot::AwbcProduct(image) = &before else {
        panic!("expected Product AWBC execution");
    };
    let mut saved = AwbcProductExecutorSaveSnapshot::from_live(
        image,
        executor.admitted_product_awbc_program().unwrap(),
    )
    .unwrap();
    saved.fiber.frames[0].function = AwbcFunctionId(u32::MAX);

    let bound = executor
        .bind_product_save_snapshot(saved)
        .expect("binding an inert image does not issue frame admission");
    assert_eq!(bound.fiber.frames[0].function, AwbcFunctionId(u32::MAX));
    assert!(executor.program_owner().same_program(&owner));
    assert_eq!(executor.snapshot().unwrap(), before);

    let refused = executor
        .restore_snapshot(ArcweftRuntimeExecutorSnapshot::AwbcProduct(bound))
        .expect_err("the real restore must reject the untrusted executable frame");
    let (executor, error) = refused.into_parts();
    assert_eq!(
        error,
        crate::executor::ArcweftRuntimeExecutorSnapshotError::RetainedValue(Box::new(
            crate::value::AwbcRuntimeValueSnapshotError::Fiber(Box::new(
                crate::awbc::fiber::FiberStateError::UnknownFunction(u32::MAX)
            ))
        ))
    );
    assert!(executor.program_owner().same_program(&owner));
    assert_eq!(executor.snapshot().unwrap(), before);
}

#[test]
fn snapshot_restore_and_hot_swap_require_exact_semantic_flow_identity() {
    let program = return_program();
    let original = program.flow_bindings[0].flow.clone();
    let replacement =
        crate::plan::FlowRuntimeId::from_checked_declaration_digest([0x52; 32], "flow.main")
            .expect("replacement Flow identity is valid");
    let mut executor = AwbcProductStepExecutor::for_entry(program.clone(), AwbcEntryId(0), 64)
        .expect("product executor starts");
    let snapshot = product_snapshot(&executor);

    let mut replacement_program = program;
    replacement_program.flow_bindings[0].flow = replacement.clone();
    replacement_program.flow_executables[0].metadata.flow = replacement.clone();
    let error = executor
        .replace_program_preserving_state(replacement_program)
        .expect_err("same-label declaration replacement must not preserve live state");
    assert!(matches!(
        error,
        AwbcProductStepBuildError::RestoreSnapshot { .. }
    ));
    assert_eq!(executor.program.flow_bindings[0].flow, original);

    let mut tampered = snapshot;
    tampered.live_flow_bindings[0].flow = replacement;
    let (_executor, error) = executor
        .restore_snapshot_owned(tampered)
        .expect_err("snapshot identity must not be inferred from a matching public label");
    assert!(matches!(
        error,
        AwbcProductStepBuildError::RestoreSnapshot { .. }
    ));
}

#[test]
fn snapshot_restore_rejects_same_label_choice_target_substitution() {
    let first =
        crate::plan::FlowRuntimeId::from_checked_declaration_digest([0x61; 32], "flow.main")
            .expect("first Flow identity");
    let second =
        crate::plan::FlowRuntimeId::from_checked_declaration_digest([0x62; 32], "flow.main")
            .expect("second Flow identity");
    let mut program = return_program();
    program.flow_bindings[0].flow = first.clone();
    program.flow_executables[0].metadata.flow = first.clone();
    let mut second_function = program.functions[0].clone();
    second_function.blocks = AwbcTableRange::new(1, 1);
    second_function.entry_block = AwbcBlockId(1);
    program.functions.push(second_function);
    let mut second_block = program.blocks[0].clone();
    second_block.owner = AwbcFunctionId(1);
    program.blocks.push(second_block);
    program.flow_bindings.push(AwbcFlowBinding {
        flow: second.clone(),
        function: AwbcFunctionId(1),
    });
    let label = AwbcStringId(u32::try_from(program.strings.len()).expect("test string index"));
    program.strings.push("zz.continue".to_owned());
    program.choices.push(AwbcChoice {
        public_id: None,
        options: AwbcTableRange::new(0, 1),
    });
    program.choice_options.push(AwbcChoiceOption {
        public_id: label,
        label,
        conditions: crate::plan::ChoiceConditions::unrestricted(),
        target: Some(AwbcFunctionId(0)),
        out_effect: None,
        effects: Vec::new(),
    });
    let executor = AwbcProductStepExecutor::for_entry(program, AwbcEntryId(0), 64)
        .expect("choice snapshot executor starts");
    let mut snapshot = product_snapshot(&executor);
    snapshot
        .live_flow_bindings
        .push(executor.program.flow_bindings[1].clone());
    let instance = snapshot
        .next_choice_instance
        .take_next(crate::runtime_id::RuntimeIdNamespace::ChoiceInstance)
        .unwrap();
    snapshot.active_choice = Some(super::snapshot::AwbcProductActiveChoiceSnapshot {
        choice: AwbcChoiceId(0),
        activation: crate::plan::ChoiceActivation {
            instance: arcweft_interaction_model::choice::ChoiceInstanceId::new(instance),
            availability: vec![crate::plan::ChoiceAvailability::Enabled].into_boxed_slice(),
        },
    });

    let (executor, error) = executor
        .restore_snapshot_owned(snapshot)
        .expect_err("same-label target substitution must not restore");
    assert!(matches!(
        error,
        AwbcProductStepBuildError::RestoreSnapshot { .. }
    ));
    assert!(executor.active_choice.is_none());
    assert_eq!(
        executor.program.flow_identity(AwbcFunctionId(0)),
        Some(&first)
    );
}

fn actor_look_program() -> AwbcProgram {
    use crate::awbc::schema::{
        AwbcLineHandleSite, AwbcLineOperation, AwbcLineTaskGroup, AwbcLineTaskNode,
        AwbcVariantCase, AwbcVariantIdentity,
    };
    use crate::entry::{
        RuntimeNominalDeclarationId, RuntimeNominalSchemaBody, RuntimeNominalSchemaCase,
        RuntimeNominalSchemaDefinition, RuntimeNominalSchemaGraph, RuntimeNominalSchemaIdentity,
        RuntimeNominalTypeId, RuntimeSchemaLimits,
    };
    use crate::pattern::{RuntimeCheckedType, RuntimeOpaqueTypeAdmission};

    let character = arcweft_character::id::CharacterId::try_new("character.alice")
        .expect("fixture character identity");
    let look =
        crate::character_nominal::RuntimeCharacterLookSourceAuthority::look_identity(&character);
    let nominal = RuntimeNominalTypeId::from_checked_digest(*look.as_bytes());
    let graph = RuntimeNominalSchemaGraph::try_new(
        [RuntimeNominalSchemaDefinition::new(
            RuntimeNominalDeclarationId::from_bytes(*look.as_bytes()),
            RuntimeNominalSchemaIdentity::new(nominal.clone(), look),
            vec![],
            RuntimeNominalSchemaBody::Variant {
                cases: vec![
                    RuntimeNominalSchemaCase::new(0, "normal".to_owned(), None),
                    RuntimeNominalSchemaCase::new(1, "bright".to_owned(), None),
                ]
                .into_boxed_slice(),
            },
        )],
        RuntimeSchemaLimits::engine_default(),
    )
    .unwrap();
    let mut program = return_program();
    program.strings = vec![
        "entry.main".to_owned(),
        "std.line.stage_actor_handle".to_owned(),
        "std.line.cue_handle".to_owned(),
        "std.character_dialogue".to_owned(),
        "content.actor_look".to_owned(),
        nominal.as_str().to_owned(),
        "normal".to_owned(),
        "bright".to_owned(),
    ];
    program.runtime_types = vec![
        AwbcRuntimeType::unit(),
        AwbcRuntimeType::new(
            RuntimeSemanticTypeId::from_bytes([0x31; 32]),
            AwbcRuntimeTypeShape::Opaque {
                producer: AwbcStringId(1),
                admission: RuntimeOpaqueTypeAdmission::ExactIdentity,
                value_class: crate::value::RuntimeOpaqueValueClass::AffineHandle(
                    crate::value::RuntimeHandleKind::StageActor,
                ),
                persistence: crate::value::RuntimeOpaquePersistence::SnapshotOnly,
                arguments: Vec::new(),
            },
        ),
        AwbcRuntimeType::new(
            RuntimeSemanticTypeId::from_bytes([0x32; 32]),
            AwbcRuntimeTypeShape::Opaque {
                producer: AwbcStringId(2),
                admission: RuntimeOpaqueTypeAdmission::ExactIdentity,
                value_class: crate::value::RuntimeOpaqueValueClass::AffineHandle(
                    crate::value::RuntimeHandleKind::Cue,
                ),
                persistence: crate::value::RuntimeOpaquePersistence::SnapshotOnly,
                arguments: Vec::new(),
            },
        ),
        AwbcRuntimeType::new(
            look,
            AwbcRuntimeTypeShape::Variant {
                owner: AwbcVariantIdentity::Nominal {
                    public_id: AwbcStringId(5),
                    layout: *graph.try_layout_hash(look).unwrap().as_bytes(),
                },
                arguments: vec![],
                cases: vec![
                    AwbcVariantCase {
                        name: AwbcStringId(6),
                        payload: None,
                    },
                    AwbcVariantCase {
                        name: AwbcStringId(7),
                        payload: None,
                    },
                ],
            },
        ),
        AwbcRuntimeType::new(
            RuntimeCheckedType::Duration.semantic_identity_digest(),
            AwbcRuntimeTypeShape::Duration,
        ),
        AwbcRuntimeType::new(
            RuntimeSemanticTypeId::from_bytes([0x35; 32]),
            AwbcRuntimeTypeShape::Tuple(vec![AwbcTypeId(1), AwbcTypeId(2), AwbcTypeId(2)]),
        ),
        AwbcRuntimeType::new(
            RuntimeSemanticTypeId::from_bytes([0x24; 32]),
            AwbcRuntimeTypeShape::Opaque {
                producer: AwbcStringId(3),
                admission: RuntimeOpaqueTypeAdmission::ExactIdentity,
                value_class: crate::value::RuntimeOpaqueValueClass::Plain,
                persistence: crate::value::RuntimeOpaquePersistence::ConstantAndSnapshot,
                arguments: Vec::new(),
            },
        ),
    ];
    program.signatures = vec![AwbcSignature {
        params: Vec::new(),
        result: None,
        effects: AwbcEffectSetId(0),
    }];
    program.constants = vec![
        AwbcConstant::Variant {
            ty: AwbcTypeId(3),
            case: 0,
            payload: None,
        },
        AwbcConstant::DurationNanos(0),
        AwbcConstant::Variant {
            ty: AwbcTypeId(3),
            case: 1,
            payload: None,
        },
        AwbcConstant::DurationNanos(120_000_000),
    ];
    program.frame_layouts = vec![
        AwbcFrameLayout {
            scopes: Vec::new(),
            slots: vec![AwbcFrameSlot {
                name: None,
                ty: AwbcTypeId(5),
                role: AwbcFrameSlotRole::Temporary,
                scope_depth: 0,
            }],
            max_scope_depth: 0,
        },
        AwbcFrameLayout {
            scopes: Vec::new(),
            slots: [
                AwbcTypeId(1),
                AwbcTypeId(3),
                AwbcTypeId(4),
                AwbcTypeId(2),
                AwbcTypeId(3),
                AwbcTypeId(4),
                AwbcTypeId(2),
                AwbcTypeId(5),
            ]
            .into_iter()
            .map(|ty| AwbcFrameSlot {
                name: None,
                ty,
                role: AwbcFrameSlotRole::Temporary,
                scope_depth: 0,
            })
            .collect(),
            max_scope_depth: 0,
        },
    ];
    program.instructions = vec![
        AwbcInstruction::LoadConst {
            dst: AwbcRegisterId(1),
            constant: AwbcConstantId(0),
        },
        AwbcInstruction::LoadConst {
            dst: AwbcRegisterId(2),
            constant: AwbcConstantId(1),
        },
        AwbcInstruction::LoadConst {
            dst: AwbcRegisterId(4),
            constant: AwbcConstantId(2),
        },
        AwbcInstruction::LoadConst {
            dst: AwbcRegisterId(5),
            constant: AwbcConstantId(3),
        },
        AwbcInstruction::ExecuteLineOperation {
            dst: Some(AwbcRegisterId(0)),
            operation: crate::awbc::schema::AwbcLineOperationId(0),
            args: Vec::new(),
        },
        AwbcInstruction::ExecuteLineOperation {
            dst: Some(AwbcRegisterId(3)),
            operation: crate::awbc::schema::AwbcLineOperationId(1),
            args: vec![AwbcRegisterId(0), AwbcRegisterId(1), AwbcRegisterId(2)],
        },
        AwbcInstruction::ExecuteLineOperation {
            dst: Some(AwbcRegisterId(6)),
            operation: crate::awbc::schema::AwbcLineOperationId(2),
            args: vec![AwbcRegisterId(0), AwbcRegisterId(4), AwbcRegisterId(5)],
        },
        AwbcInstruction::MakeTuple {
            dst: AwbcRegisterId(7),
            items: vec![AwbcRegisterId(0), AwbcRegisterId(3), AwbcRegisterId(6)],
        },
        AwbcInstruction::CommitDialogueResult {
            source: AwbcRegisterId(7),
        },
    ];
    program.blocks = vec![
        AwbcBlock {
            owner: AwbcFunctionId(0),
            instructions: AwbcTableRange::new(0, 0),
            terminator: AwbcTerminator::Return { value: None },
            safe_point: AwbcSafePointKind::FlowEntry,
            source_map: None,
        },
        AwbcBlock {
            owner: AwbcFunctionId(1),
            instructions: AwbcTableRange::new(0, 9),
            terminator: AwbcTerminator::Return { value: None },
            safe_point: AwbcSafePointKind::CallableBoundary,
            source_map: None,
        },
    ];
    program.functions[0].blocks = AwbcTableRange::new(0, 1);
    program.functions[0].entry_block = AwbcBlockId(0);
    program.functions.push(AwbcFunction {
        definition: crate::plan::RuntimeFunctionDefinitionIdentity::from_accepted_identity(*blake3::hash(b"crates.arcweft-core.src.awbc.product_step.tests.actor_look_program.definition.0.v1\0").as_bytes()),
        semantic_role: crate::plan::RuntimeFunctionSemanticRole::Ordinary,
        public_id: None,
        kind: AwbcFunctionKind::LineActivation,
        signature: AwbcSignatureId(0),
        type_context: None,
        input_ownership: Vec::new(),
        frame_layout: AwbcFrameLayoutId(1),
        blocks: AwbcTableRange::new(1, 1),
        entry_block: AwbcBlockId(1),
        flags: AwbcFunctionFlags::default(),
    });
    program.line_operations = vec![
        AwbcLineOperation::AcquireActor {
            group: crate::awbc::schema::AwbcLineTaskGroupId(0),
            site: crate::awbc::schema::AwbcLineHandleSiteId(0),
            character: character.clone(),
            scope: crate::line_task::RuntimeLineHandleScope::Line,
            result_type: AwbcTypeId(1),
        },
        AwbcLineOperation::ActorLook {
            group: crate::awbc::schema::AwbcLineTaskGroupId(0),
            site: crate::awbc::schema::AwbcLineHandleSiteId(1),
            character: character.clone(),
            actor_type: AwbcTypeId(1),
            look_type: AwbcTypeId(3),
            result_type: AwbcTypeId(2),
        },
        AwbcLineOperation::ActorLook {
            group: crate::awbc::schema::AwbcLineTaskGroupId(0),
            site: crate::awbc::schema::AwbcLineHandleSiteId(2),
            character: character.clone(),
            actor_type: AwbcTypeId(1),
            look_type: AwbcTypeId(3),
            result_type: AwbcTypeId(2),
        },
    ];
    let template = crate::runtime_id::RuntimeDialogueContentTemplateId::from_zero_based(0)
        .expect("actor look template identity");
    program.content_templates = vec![AwbcDialogueContentTemplate {
        id: template,
        digest: crate::entry::RuntimeDialogueContentTemplateDigest::ZERO,
        slots: Vec::new(),
        effects: Vec::new(),
    }];
    program.content_units = vec![AwbcContentUnit {
        public_id: AwbcStringId(4),
        template,
        marks: Vec::new(),
        effect_site_count: 0,
        line_task_group: Some(crate::awbc::schema::AwbcLineTaskGroupId(0)),
        display: None,
        source: None,
        resources: Vec::new(),
    }];
    program.line_task_nodes = vec![AwbcLineTaskNode::Sequence(Vec::new())];
    program.line_task_groups = vec![AwbcLineTaskGroup {
        shared_inputs: Vec::new(),
        activation: AwbcFunctionId(1),
        result_type: AwbcTypeId(5),
        handle_sites: vec![
            AwbcLineHandleSite {
                source_ordinal: 0,
                kind: crate::value::RuntimeHandleKind::StageActor,
                result_type: AwbcTypeId(1),
                character: Some(character.clone()),
                scheduled_child: None,
            },
            AwbcLineHandleSite {
                source_ordinal: 1,
                kind: crate::value::RuntimeHandleKind::Cue,
                result_type: AwbcTypeId(2),
                character: Some(character.clone()),
                scheduled_child: None,
            },
            AwbcLineHandleSite {
                source_ordinal: 2,
                kind: crate::value::RuntimeHandleKind::Cue,
                result_type: AwbcTypeId(2),
                character: Some(character),
                scheduled_child: None,
            },
        ],
        root: crate::awbc::schema::AwbcLineTaskNodeId(0),
        nodes: AwbcTableRange::new(0, 1),
        cancel_handlers: Vec::new(),
        cleanup_completed: None,
        cleanup_cancelled: None,
        cleanup_failed: None,
        cleanup: crate::awbc::schema::AwbcLineCleanupPolicy {
            child_tasks: crate::awbc::schema::AwbcChildCleanup::Finish,
            presentation: crate::awbc::schema::AwbcPresentationCleanup::KeepRegistered,
            audio: crate::awbc::schema::AwbcAudioCleanup::KeepRegistered,
        },
    }];
    program.patterns = vec![AwbcPattern::Bind {
        target: AwbcRegisterId(0),
        mutable: false,
        expected: Some(AwbcTypeId(5)),
    }];
    program.canonicalize_string_table();
    program
        .verify(Default::default(), Default::default())
        .expect("two-look/out-return AWBC program verifies");
    program
}

fn scheduled_actor_look_program() -> AwbcProgram {
    let mut program = actor_look_program();
    program.line_operations[2] = crate::awbc::schema::AwbcLineOperation::Schedule {
        group: crate::awbc::schema::AwbcLineTaskGroupId(0),
        site: crate::awbc::schema::AwbcLineHandleSiteId(2),
        child: crate::awbc::schema::AwbcLineTaskNodeId(1),
        captures: vec![
            crate::awbc::schema::AwbcLineScheduledCapture {
                local: crate::runtime_id::RuntimeLocalDeclarationId::from_accepted_ordinal(
                    std::num::NonZeroU32::new(1).expect("first capture local"),
                ),
                ty: AwbcTypeId(1),
            },
            crate::awbc::schema::AwbcLineScheduledCapture {
                local: crate::runtime_id::RuntimeLocalDeclarationId::from_accepted_ordinal(
                    std::num::NonZeroU32::new(2).expect("second capture local"),
                ),
                ty: AwbcTypeId(2),
            },
        ],
        result_type: AwbcTypeId(2),
    };
    program.instructions[6] = AwbcInstruction::ExecuteLineOperation {
        dst: Some(AwbcRegisterId(6)),
        operation: crate::awbc::schema::AwbcLineOperationId(2),
        args: vec![AwbcRegisterId(5), AwbcRegisterId(0), AwbcRegisterId(3)],
    };
    program.instructions.truncate(7);
    program.blocks[1].instructions = AwbcTableRange::new(0, 7);
    program.line_task_nodes = vec![
        crate::awbc::schema::AwbcLineTaskNode::Sequence(vec![
            crate::awbc::schema::AwbcLineTaskNodeId(1),
        ]),
        crate::awbc::schema::AwbcLineTaskNode::Child {
            trigger: crate::awbc::schema::AwbcLineTaskTrigger::Scheduled(
                crate::awbc::schema::AwbcLineHandleSiteId(2),
            ),
            join: crate::awbc::schema::AwbcChildJoinPolicy::Join,
            cancel: crate::awbc::schema::AwbcChildCancelPolicy::CancelAndJoin,
            scope: crate::awbc::schema::AwbcLineTaskNodeId(2),
        },
        crate::awbc::schema::AwbcLineTaskNode::Action(AwbcFunctionId(2)),
    ];
    let group = &mut program.line_task_groups[0];
    group.nodes = AwbcTableRange::new(0, 3);
    group.root = crate::awbc::schema::AwbcLineTaskNodeId(0);
    group.handle_sites[2].scheduled_child = Some(crate::awbc::schema::AwbcLineTaskNodeId(1));
    group.handle_sites[2].character = None;

    program.signatures.push(AwbcSignature {
        params: vec![AwbcTypeId(1), AwbcTypeId(2)],
        result: None,
        effects: AwbcEffectSetId(0),
    });
    program.frame_layouts.push(AwbcFrameLayout {
        scopes: Vec::new(),
        slots: [AwbcTypeId(1), AwbcTypeId(2)]
            .into_iter()
            .map(|ty| AwbcFrameSlot {
                name: None,
                ty,
                role: AwbcFrameSlotRole::Parameter,
                scope_depth: 0,
            })
            .collect(),
        max_scope_depth: 0,
    });
    program.functions.push(AwbcFunction {
        definition: crate::plan::RuntimeFunctionDefinitionIdentity::from_accepted_identity(*blake3::hash(b"crates.arcweft-core.src.awbc.product_step.tests.scheduled_actor_look_program.definition.0.v1\0").as_bytes()),
        semantic_role: crate::plan::RuntimeFunctionSemanticRole::Ordinary,
        public_id: None,
        kind: AwbcFunctionKind::LineTask,
        signature: AwbcSignatureId(1),
        type_context: None,
        input_ownership: vec![
            AwbcFunctionInputOwnership::capture(
                manual_awbc_capture_origin(
                    "arcweft-core.src.awbc.product_step.tests.scheduled_actor_look_program.input-a",
                ),
                0,
                crate::plan::RuntimeFunctionCaptureMode::Move,
            ),
            AwbcFunctionInputOwnership::capture(
                manual_awbc_capture_origin(
                    "arcweft-core.src.awbc.product_step.tests.scheduled_actor_look_program.input-b",
                ),
                1,
                crate::plan::RuntimeFunctionCaptureMode::Move,
            ),
        ],
        frame_layout: AwbcFrameLayoutId(2),
        blocks: AwbcTableRange::new(2, 1),
        entry_block: AwbcBlockId(2),
        flags: AwbcFunctionFlags::default(),
    });
    program.blocks.push(AwbcBlock {
        owner: AwbcFunctionId(2),
        instructions: AwbcTableRange::new(7, 0),
        terminator: AwbcTerminator::Return { value: None },
        safe_point: AwbcSafePointKind::CallableBoundary,
        source_map: None,
    });
    program
        .verify(Default::default(), Default::default())
        .expect("valid scheduled-capture program verifies before runtime corruption");
    program
}

fn actor_effect_program() -> AwbcProgram {
    let mut program = actor_look_program();
    let level = constant_string(&mut program, "info");
    let fallback_message = constant_string(&mut program, "actor handle observed");
    program.signatures.push(AwbcSignature {
        params: vec![AwbcTypeId(1)],
        result: None,
        effects: AwbcEffectSetId(0),
    });
    program.effect_plans = vec![AwbcEffectPlan {
        signature: AwbcSignatureId(1),
        capability: None,
        payload: crate::awbc::schema::AwbcEffectPayload::Log(vec![level, fallback_message]),
        resources: Vec::new(),
    }];
    program.instructions.truncate(6);
    program.instructions[5] = AwbcInstruction::EmitEffect {
        effect: AwbcEffectPlanId(0),
        args: vec![AwbcRegisterId(0)],
    };
    program.blocks[1].instructions = AwbcTableRange::new(0, 6);
    program.canonicalize_string_table();
    program
        .verify(Default::default(), Default::default())
        .expect("affine dynamic-effect program verifies");
    program
}

fn begin_actor_look_dialogue(
    executor: &mut AwbcProductStepExecutor,
) -> crate::runtime_id::DialogueActivationId {
    begin_fixture_dialogue(executor, Vec::new())
}
fn publish_actor_stage_outcome(
    executor: &mut AwbcProductStepExecutor,
    activation: &crate::runtime_id::DialogueActivationId,
    outcome: crate::presentation::RuntimeStageCommandOutcome,
) {
    let mut transaction = executor
        .dialogues
        .begin_transaction(activation)
        .expect("outcome transaction remains registered");
    transaction
        .frame_mut()
        .pending_line_outcomes
        .push(crate::presentation::RuntimeLineHostOutcome::Stage(outcome));
    commit_test_dialogue_transaction(executor, transaction);
}

fn step_actor_activation_output(
    executor: &mut AwbcProductStepExecutor,
    activation: &crate::runtime_id::DialogueActivationId,
    backend: &mut impl crate::pure::RuntimeCallBackend,
) -> Result<crate::step::RuntimeStepOutput, ProductStepError> {
    let mut transaction = executor
        .dialogues
        .begin_transaction(activation)
        .expect("activation transaction remains registered");
    let mut progress = executor.step_dialogue_activation(&mut transaction, backend)?;
    let receipt = commit_test_dialogue_transaction(executor, transaction);
    let mut output = crate::step::RuntimeStepOutput::default();
    if let Some(batch) = progress.execution.take() {
        executor.commit_line_task_commands(batch, &mut output);
    }
    output
        .requests
        .line_commands
        .extend(receipt.into_line().into_commands());
    Ok(output)
}

#[test]
fn invalid_schedule_schema_preserves_admitted_captures_before_failure_close() {
    let mut executor = AwbcProductStepExecutor::for_entry(
        dialogue_parent_program(
            scheduled_actor_look_program(),
            AwbcContentUnitId(0),
            AwbcTypeId(6),
        ),
        AwbcEntryId(0),
        64,
    )
    .expect("valid scheduled-capture Product executor starts");
    let activation = begin_actor_look_dialogue(&mut executor);
    let mut backend = crate::pure::VmRuntimePureCallBackend::default();
    let mut actor_token = None;
    let mut cue_token = None;
    let mut staged_error = None;
    for _ in 0..12 {
        let mut transaction = executor
            .dialogues
            .begin_transaction(&activation)
            .expect("activation transaction remains registered");
        match executor.step_dialogue_activation(&mut transaction, &mut backend) {
            Ok(mut progress) => {
                let receipt = commit_test_dialogue_transaction(&mut executor, transaction);
                let mut output = crate::step::RuntimeStepOutput::default();
                if let Some(batch) = progress.execution.take() {
                    executor.commit_line_task_commands(batch, &mut output);
                }
                output
                    .requests
                    .line_commands
                    .extend(receipt.into_line().into_commands());
                for command in output.requests.line_commands {
                    match command {
                        crate::presentation::RuntimeLineHostCommand::Stage(
                            crate::presentation::RuntimeStageCommand::AcquireActor {
                                command,
                                actor,
                                ..
                            },
                        ) => {
                            actor_token = Some(actor.clone());
                            publish_actor_stage_outcome(
                                &mut executor,
                                &activation,
                                crate::presentation::RuntimeStageCommandOutcome::Acquired {
                                    command,
                                    actor,
                                },
                            );
                        }
                        crate::presentation::RuntimeLineHostCommand::Stage(
                            crate::presentation::RuntimeStageCommand::SetCharacterLook {
                                command,
                                cue,
                                ..
                            },
                        ) => {
                            cue_token = Some(cue.clone());
                            publish_actor_stage_outcome(
                                &mut executor,
                                &activation,
                                crate::presentation::RuntimeStageCommandOutcome::Accepted {
                                    command,
                                    cue,
                                },
                            );
                            // The actor, cue and delay have all been produced
                            // under the admitted schema. Corrupt only the next
                            // Schedule boundary; resume admission must preserve
                            // those same owned values and ledger leases.
                            let crate::awbc::schema::AwbcLineOperation::Schedule {
                                captures, ..
                            } = &mut std::sync::Arc::make_mut(&mut executor.program.program)
                                .line_operations[2]
                            else {
                                unreachable!("fixture Schedule remains present");
                            };
                            captures[1].local = captures[0].local;
                        }
                        other => panic!("unexpected schedule fixture command: {other:?}"),
                    }
                }
            }
            Err(error) => {
                staged_error = Some((transaction, error));
                break;
            }
        }
    }

    let (transaction, error) = staged_error.expect("duplicate schedule local is rejected");
    assert!(
        matches!( &error, ProductStepError::DialogueRegistry(crate::line_task::RuntimeDialogueRegistrySnapshotError::Value(crate::value::AwbcRuntimeValueSnapshotError::ResumeOwnership(source))) if matches!(source.as_ref(), crate::awbc::verify::AwbcVerifyError::InvalidInvariant { .. })),
        "{error:?}"
    );
    let ProductDialoguePhase::Activating {
        fiber,
        pending: None,
    } = &transaction.frame().phase
    else {
        panic!("failed Schedule returns to the live activation phase");
    };
    let frame = fiber.active_frame().expect("activation frame remains live");
    for register in [AwbcRegisterId(0), AwbcRegisterId(3), AwbcRegisterId(5)] {
        assert!(
            frame.registers[register.index()].as_ref().is_some(),
            "Schedule source register {} is restored",
            register.0
        );
    }
    let line = transaction.line();
    assert!(line.scheduled().is_empty());
    for (register, token) in [
        (
            AwbcRegisterId(0),
            actor_token.expect("acquired actor token"),
        ),
        (AwbcRegisterId(3), cue_token.expect("first look cue token")),
    ] {
        let owner = crate::value::ownership::RuntimeOwnedSlotId::AwbcRegister {
            execution: executor.facade_fiber.execution,
            fiber: fiber.instance,
            frame: frame.instance,
            register,
        };
        assert_eq!(
            line.ledger()
                .lease(&token)
                .expect("restored capture lease remains present")
                .owner(),
            &crate::line_task::RuntimeHandleOwnerSlot::ActivationLocal(owner)
        );
    }
    assert!(line.ledger().leases().values().all(|lease| !matches!(
        lease.owner(),
        crate::line_task::RuntimeHandleOwnerSlot::ActivationLocal(
            crate::value::ownership::RuntimeOwnedSlotId::AwbcLineObservationArg { .. }
        )
    )));

    let mut output = crate::step::RuntimeStepOutput::default();
    let _terminal = executor.begin_product_dialogue_failure(transaction, error, &mut output);
    let closing = executor
        .dialogues
        .begin_transaction(&activation)
        .expect("failure-close activation remains registered");
    let _terminal = executor.resume_product_dialogue_abandoned_close(closing, &mut output);
    assert!(!output.requests.line_commands.is_empty());
    assert!(!output.diagnostics.is_empty());
}

#[test]
fn activation_effect_moves_affine_handle_through_effect_observation_and_default_drop() {
    let mut executor = AwbcProductStepExecutor::for_entry(
        dialogue_parent_program(actor_effect_program(), AwbcContentUnitId(0), AwbcTypeId(6)),
        AwbcEntryId(0),
        64,
    )
    .expect("affine-effect Product executor starts");
    let activation = begin_actor_look_dialogue(&mut executor);
    let mut backend = crate::pure::VmRuntimePureCallBackend::default();
    let mut actor = None;

    for _ in 0..5 {
        let output = step_actor_activation_output(&mut executor, &activation, &mut backend)
            .expect("actor acquisition prefix progresses");
        for command in output.requests.line_commands {
            let crate::presentation::RuntimeLineHostCommand::Stage(
                crate::presentation::RuntimeStageCommand::AcquireActor {
                    command,
                    actor: token,
                    ..
                },
            ) = command
            else {
                panic!("unexpected affine-effect prefix command: {command:?}");
            };
            actor = Some(token.clone());
            publish_actor_stage_outcome(
                &mut executor,
                &activation,
                crate::presentation::RuntimeStageCommandOutcome::Acquired {
                    command,
                    actor: token,
                },
            );
        }
    }
    let actor = actor.expect("AcquireActor produced the affine source value");
    step_actor_activation_output(&mut executor, &activation, &mut backend)
        .expect("activation accepts the actor acquisition outcome");
    let output = step_actor_activation_output(&mut executor, &activation, &mut backend)
        .expect("affine dynamic effect commits with its drop reconciliation");

    assert!(matches!(
        output.effects.line.as_slice(),
        [crate::effect::LineEffectRequest::Log(_)]
    ));
    assert!(output.requests.line_commands.iter().any(|command| matches!(
        command,
        crate::presentation::RuntimeLineHostCommand::Stage(
            crate::presentation::RuntimeStageCommand::ReleaseActor { actor: released, .. }
        ) if released == &actor
    )));
    let transaction = executor
        .dialogues
        .begin_transaction(&activation)
        .expect("effect step leaves a valid activation transaction");
    let ProductDialoguePhase::Activating { fiber, .. } = &transaction.frame().phase else {
        panic!("effect step remains in activation");
    };
    assert!(
        fiber
            .active_frame()
            .expect("activation frame remains live")
            .registers[0]
            .is_vacant()
    );
    let lease = transaction
        .line()
        .ledger()
        .lease(&actor)
        .expect("effect-drop lease remains until host release outcome");
    assert_eq!(
        lease.state(),
        crate::line_task::RuntimeHandleLeaseState::Cancelling
    );
    assert!(matches!(
        lease.owner(),
        crate::line_task::RuntimeHandleOwnerSlot::ActivationLocal(
            crate::value::ownership::RuntimeOwnedSlotId::AwbcEffectObservationArg { .. }
        )
    ));
    commit_test_dialogue_transaction(&mut executor, transaction);
    executor
        .snapshot_for_save()
        .expect("pending effect-triggered release is snapshot-safe");
}

#[test]
fn dialogue_frame_joins_the_original_bank_before_capture_or_restore() {
    use crate::entry::{RuntimeSchemaError, RuntimeSchemaLimits};
    use crate::value::{AwbcRuntimeValueSnapshotError, RuntimeRetainedValueAdmission};
    let (executor, _) = initial_actor_dialogue_executor();
    let frame = executor.dialogues.active_frame().unwrap();
    let line = executor.dialogues.active_line().unwrap();
    let owner = crate::task::RuntimeProgramOwner::Awbc(executor.program_arc());
    let snapshot = executor.snapshot().unwrap();
    let before = serde_json::to_vec(&snapshot.dialogues).unwrap();
    let limits = |max_nodes| RuntimeSchemaLimits {
        max_nodes,
        ..RuntimeSchemaLimits::engine_default()
    };
    let unrelated =
        crate::task::RuntimeProgramOwner::Awbc(std::sync::Arc::new(executor.program().clone()));
    let mut foreign = RuntimeRetainedValueAdmission::for_program(
        unrelated,
        RuntimeSchemaLimits::engine_default(),
    );
    assert_eq!(
        frame
            .admit_retained(
                &executor.program,
                &frame.activation,
                line,
                &mut foreign,
                None
            )
            .unwrap_err(),
        crate::line_task::RuntimeDialogueRegistrySnapshotError::Value(
            AwbcRuntimeValueSnapshotError::Message {
                message: "dialogue frame admission requires its original AWBC program owner"
                    .to_owned()
            }
        )
    );
    let mut live_admission = RuntimeRetainedValueAdmission::for_program(owner.clone(), limits(2));
    live_admission.validate(&RuntimeValue::Unit).unwrap();
    let error = frame
        .admit_retained(
            &executor.program,
            &frame.activation,
            line,
            &mut live_admission,
            None,
        )
        .unwrap_err();
    assert_eq!(
        error,
        crate::line_task::RuntimeDialogueRegistrySnapshotError::Value(
            AwbcRuntimeValueSnapshotError::Resource(RuntimeSchemaError::BudgetExceeded {
                budget: "nodes"
            })
        )
    );
    assert_eq!(
        frame
            .admit_retained(
                &executor.program,
                &frame.activation,
                line,
                &mut live_admission,
                None,
            )
            .unwrap_err(),
        error
    );
    let mut exact = RuntimeRetainedValueAdmission::for_program(owner.clone(), limits(3));
    exact.validate(&RuntimeValue::Unit).unwrap();
    frame
        .admit_retained(&executor.program, &frame.activation, line, &mut exact, None)
        .unwrap();
    snapshot
        .dialogues
        .try_visit_active(|_, saved, saved_line| {
            let mut inert = RuntimeRetainedValueAdmission::for_program(owner.clone(), limits(2));
            inert
                .validate_snapshot(&crate::value::AwbcRuntimeValueSnapshot::Unit)
                .unwrap();
            assert_eq!(
                saved
                    .admit_retained(&executor.program, saved_line, &mut inert)
                    .unwrap_err(),
                error
            );
            assert_eq!(
                saved
                    .admit_retained(&executor.program, saved_line, &mut inert)
                    .unwrap_err(),
                error
            );
            let mut exact = RuntimeRetainedValueAdmission::for_program(owner.clone(), limits(3));
            exact
                .validate_snapshot(&crate::value::AwbcRuntimeValueSnapshot::Unit)
                .unwrap();
            saved
                .admit_retained(&executor.program, saved_line, &mut exact)
                .unwrap();
            Ok::<_, std::convert::Infallible>(())
        })
        .unwrap();
    assert_eq!(serde_json::to_vec(&snapshot.dialogues).unwrap(), before);
    executor.validate_snapshot(&snapshot).unwrap();
}
#[test]
fn dialogue_frame_cannot_replace_the_original_registry_activation() {
    let (executor, activation) = initial_actor_dialogue_executor();
    let mut snapshot = executor.snapshot().unwrap();
    let mut encoded = serde_json::to_value(&snapshot.dialogues).unwrap();
    let replacement = crate::runtime_id::DialogueActivationId::new(
        executor.program.artifact_fingerprint(),
        executor.facade_fiber.persistent_id,
        crate::runtime_id::RuntimeDialogueContentPlanId::from_accepted_ordinal(
            std::num::NonZeroU32::MIN,
        ),
        activation.occurrence() + 1,
    );
    encoded["entries"][0]["Active"]["frame"]["activation"] =
        serde_json::to_value(replacement).unwrap();
    snapshot.dialogues = serde_json::from_value(encoded).unwrap();
    let before = serde_json::to_vec(&snapshot.dialogues).unwrap();
    let error = AwbcProductExecutorSaveSnapshot::from_live(&snapshot, executor.admitted_program())
        .unwrap_err();
    let rejection = crate::value::AwbcRuntimeValueSnapshotError::Fiber(Box::new(
        crate::awbc::fiber::FiberStateError::InvalidDialogueReceiver { activation },
    ));
    assert_eq!(
        error,
        super::AwbcProductSaveError::Value(Box::new(rejection.clone()))
    );
    assert_eq!(serde_json::to_vec(&snapshot.dialogues).unwrap(), before);
    assert_eq!(
        executor.validate_snapshot(&snapshot),
        Err(AwbcProductStepBuildError::RestoreValue(Box::new(rejection)))
    );
}

#[test]
fn dialogue_activation_rejects_an_independently_valid_foreign_root_before_copy() {
    let (mut executor, activation) = initial_actor_dialogue_executor();
    let owner = crate::task::RuntimeProgramOwner::Awbc(executor.program_arc());
    let mut snapshot = executor.snapshot().unwrap();
    snapshot
        .fiber
        .admit_retained(
            &mut crate::value::RuntimeRetainedValueAdmission::for_program(
                owner.clone(),
                crate::entry::RuntimeSchemaLimits::engine_default(),
            ),
        )
        .unwrap();
    let mut encoded = serde_json::to_value(&snapshot.dialogues).unwrap();
    let original = executor
        .dialogues
        .active_frame()
        .unwrap()
        .activation_fiber()
        .unwrap();
    let dialogue_instance = original.instance;
    let crate::awbc::fiber::AwbcFiberRoot::Function(expected) = original.root else {
        panic!("activation starts at a function");
    };
    let mut foreign_root = snapshot.fiber.clone();
    // Keep the issued physical coordinates valid so the original root-contract
    // rejection remains the invariant under test, independently of bank checks.
    foreign_root.instance = dialogue_instance;
    foreign_root.root = crate::awbc::fiber::AwbcFiberRoot::Function(
        executor.fiber.active_frame().unwrap().function,
    );
    foreign_root.presentation_bank =
        crate::runtime_id::RuntimePresentationBankId::Dialogue { activation };
    foreign_root
        .admit_retained(
            &mut crate::value::RuntimeRetainedValueAdmission::for_program(
                owner.clone(),
                crate::entry::RuntimeSchemaLimits::engine_default(),
            ),
        )
        .unwrap();
    encoded["entries"][0]["Active"]["frame"]["phase"]["Activating"]["fiber"] =
        serde_json::to_value(&foreign_root).unwrap();
    snapshot.dialogues = serde_json::from_value(encoded).unwrap();
    let before = serde_json::to_vec(&snapshot.dialogues).unwrap();
    let error = AwbcProductExecutorSaveSnapshot::from_live(&snapshot, executor.admitted_program())
        .unwrap_err();
    let rejection = crate::value::AwbcRuntimeValueSnapshotError::ActivationRoot {
        expected,
        actual: foreign_root.root,
    };
    assert_eq!(
        error,
        super::AwbcProductSaveError::Value(Box::new(rejection.clone()))
    );
    assert_eq!(serde_json::to_vec(&snapshot.dialogues).unwrap(), before);
    assert_eq!(
        executor.validate_snapshot(&snapshot).unwrap_err(),
        AwbcProductStepBuildError::RestoreValue(Box::new(rejection.clone()))
    );

    let entry = FiberState::for_function_in_context(
        &executor.program,
        crate::awbc::fiber::AwbcFiberRoot::Function(
            executor.fiber.active_frame().unwrap().function,
        ),
        executor.fiber.active_frame().unwrap().function,
        crate::awbc::fiber::FiberCreationContext::new(
            dialogue_instance,
            0,
            64,
            crate::runtime_id::RuntimePresentationBankId::Dialogue { activation },
        ),
    )
    .unwrap();
    entry
        .admit_retained(
            &mut crate::value::RuntimeRetainedValueAdmission::for_program(
                owner,
                crate::entry::RuntimeSchemaLimits::engine_default(),
            ),
        )
        .unwrap();
    let mut transaction = executor.dialogues.begin_transaction(&activation).unwrap();
    let ProductDialoguePhase::Activating { fiber, .. } = &mut transaction.frame_mut().phase else {
        panic!("fixture activates");
    };
    *fiber = entry;
    commit_test_dialogue_transaction(&mut executor, transaction);
    let error = executor.snapshot().unwrap_err();
    assert_eq!(
        error,
        super::AwbcProductSaveError::Value(Box::new(rejection))
    );
}

fn initial_actor_dialogue_executor() -> (
    AwbcProductStepExecutor,
    crate::runtime_id::DialogueActivationId,
) {
    let mut executor = AwbcProductStepExecutor::for_entry(
        dialogue_parent_program(actor_look_program(), AwbcContentUnitId(0), AwbcTypeId(6)),
        AwbcEntryId(0),
        64,
    )
    .expect("two-look Product executor starts");
    let activation = begin_actor_look_dialogue(&mut executor);
    (executor, activation)
}
#[test]
fn actor_look_borrows_one_stage_actor_across_two_looks_and_out_return() {
    let (mut executor, activation) = initial_actor_dialogue_executor();

    fn activation_step(
        executor: &mut AwbcProductStepExecutor,
        activation: &crate::runtime_id::DialogueActivationId,
    ) -> Vec<crate::presentation::RuntimeLineHostCommand> {
        let mut transaction = executor
            .dialogues
            .begin_transaction(activation)
            .expect("activation transaction remains registered");
        let mut backend = crate::pure::VmRuntimePureCallBackend::default();
        let mut progress = executor
            .step_dialogue_activation(&mut transaction, &mut backend)
            .expect("one activation instruction progresses");
        let receipt = commit_test_dialogue_transaction(executor, transaction);
        let mut output = crate::step::RuntimeStepOutput::default();
        if let Some(batch) = progress.execution.take() {
            executor.commit_line_task_commands(batch, &mut output);
        }
        output
            .requests
            .line_commands
            .extend(receipt.into_line().into_commands());
        output.requests.line_commands
    }

    fn publish_stage_outcome(
        executor: &mut AwbcProductStepExecutor,
        activation: &crate::runtime_id::DialogueActivationId,
        outcome: crate::presentation::RuntimeStageCommandOutcome,
    ) {
        let mut transaction = executor
            .dialogues
            .begin_transaction(activation)
            .expect("outcome transaction remains registered");
        transaction
            .frame_mut()
            .pending_line_outcomes
            .push(crate::presentation::RuntimeLineHostOutcome::Stage(outcome));
        commit_test_dialogue_transaction(executor, transaction);
    }

    let mut stage_actor = None;
    let mut look_rows = Vec::new();
    let mut committed = false;
    for _ in 0..24 {
        for command in activation_step(&mut executor, &activation) {
            match command {
                crate::presentation::RuntimeLineHostCommand::Stage(
                    crate::presentation::RuntimeStageCommand::AcquireActor {
                        command, actor, ..
                    },
                ) => {
                    assert!(stage_actor.replace(actor.clone()).is_none());
                    publish_stage_outcome(
                        &mut executor,
                        &activation,
                        crate::presentation::RuntimeStageCommandOutcome::Acquired {
                            command,
                            actor,
                        },
                    );
                }
                crate::presentation::RuntimeLineHostCommand::Stage(
                    crate::presentation::RuntimeStageCommand::SetCharacterLook {
                        command,
                        cue,
                        actor,
                        look,
                        crossfade,
                        ..
                    },
                ) => {
                    assert_eq!(Some(&actor), stage_actor.as_ref());
                    look_rows.push((actor, cue.clone(), look, crossfade));
                    publish_stage_outcome(
                        &mut executor,
                        &activation,
                        crate::presentation::RuntimeStageCommandOutcome::Accepted { command, cue },
                    );
                }
                other => panic!("unexpected two-look command: {other:?}"),
            }
        }
        let line = executor
            .dialogues
            .active_line()
            .expect("activation line remains registered");
        if matches!(
            line.result(),
            crate::line_task::RuntimeDialogueResultState::Committed { .. }
        ) {
            committed = true;
            break;
        }
    }
    assert!(committed, "activation commits its typed out value");
    assert_eq!(look_rows.len(), 2);
    assert_eq!(look_rows[0].0, look_rows[1].0);
    assert_ne!(look_rows[0].1, look_rows[1].1);
    assert_eq!(look_rows[0].2.as_str(), "normal");
    assert_eq!(look_rows[1].2.as_str(), "bright");
    assert_eq!(look_rows[0].3, crate::time::LogicalDuration::default());
    assert_eq!(
        look_rows[1].3,
        crate::time::LogicalDuration::from_nanos(120_000_000)
    );

    let line = executor
        .dialogues
        .active_line()
        .expect("committed out value remains registered");
    let crate::line_task::RuntimeDialogueResultState::Committed { ty, value } = line.result()
    else {
        panic!("two-look activation must commit its out value");
    };
    assert_eq!(*ty, AwbcTypeId(5));
    let RuntimeValue::Tuple(values) = value else {
        panic!("out value contains actor and both look handles");
    };
    assert_eq!(values.len(), 3);
    let actor_token = crate::line_task::RuntimeLineHandleLedger::token_from_value(&values[0])
        .expect("out actor handle token");
    let first_cue = crate::line_task::RuntimeLineHandleLedger::token_from_value(&values[1])
        .expect("first out cue token");
    let second_cue = crate::line_task::RuntimeLineHandleLedger::token_from_value(&values[2])
        .expect("second out cue token");
    assert_eq!(Some(&actor_token), stage_actor.as_ref());
    assert_eq!(first_cue, look_rows[0].1);
    assert_eq!(second_cue, look_rows[1].1);
    for token in [&actor_token, &first_cue, &second_cue] {
        assert!(matches!(
            line.ledger()
                .lease(token)
                .expect("out handle remains in the activation ledger")
                .owner(),
            crate::line_task::RuntimeHandleOwnerSlot::DialogueResult(_)
        ));
    }
}

fn mark_selector_program(
    cancellation_action: arcweft_interaction_model::input::InputActionId,
) -> AwbcProgram {
    let mut program = return_program();
    let mark = crate::runtime_id::RuntimeDialogueMarkId::from_zero_based(0).expect("mark identity");
    program.strings = vec![
        "entry.main".to_owned(),
        "selected-result".to_owned(),
        "std.character_dialogue".to_owned(),
    ];
    program.runtime_types = vec![
        AwbcRuntimeType::unit(),
        AwbcRuntimeType::new(
            crate::pattern::RuntimeCheckedType::String.semantic_identity_digest(),
            AwbcRuntimeTypeShape::String,
        ),
        AwbcRuntimeType::new(
            RuntimeSemanticTypeId::from_bytes([0x24; 32]),
            AwbcRuntimeTypeShape::Opaque {
                producer: AwbcStringId(2),
                admission: crate::pattern::RuntimeOpaqueTypeAdmission::ExactIdentity,
                value_class: crate::value::RuntimeOpaqueValueClass::Plain,
                persistence: crate::value::RuntimeOpaquePersistence::ConstantAndSnapshot,
                arguments: Vec::new(),
            },
        ),
    ];
    program.frame_layouts[0].slots.push(AwbcFrameSlot {
        name: None,
        ty: AwbcTypeId(1),
        role: AwbcFrameSlotRole::Temporary,
        scope_depth: 0,
    });
    program.constants = vec![AwbcConstant::String(AwbcStringId(1))];
    program.patterns = vec![AwbcPattern::Bind {
        target: AwbcRegisterId(0),
        mutable: false,
        expected: Some(AwbcTypeId(1)),
    }];
    program.frame_layouts.push(AwbcFrameLayout {
        scopes: Vec::new(),
        slots: vec![AwbcFrameSlot {
            name: None,
            ty: AwbcTypeId(1),
            role: AwbcFrameSlotRole::Temporary,
            scope_depth: 0,
        }],
        max_scope_depth: 0,
    });
    program.functions.extend([
        AwbcFunction {
            definition: crate::plan::RuntimeFunctionDefinitionIdentity::from_accepted_identity(*blake3::hash(b"crates.arcweft-core.src.awbc.product_step.tests.mark_selector_program.definition.0.v1\0").as_bytes()),
            semantic_role: crate::plan::RuntimeFunctionSemanticRole::Ordinary,
            public_id: None,
            kind: AwbcFunctionKind::LineActivation,
            signature: AwbcSignatureId(0),
            type_context: None,
            input_ownership: (0..program.signatures[AwbcSignatureId(0).index()].params.len())
                .map(|position| {
                    AwbcFunctionInputOwnership::capture(
                manual_awbc_capture_origin(&format!("arcweft-core.src.awbc.product_step.tests.mark_selector_program.input-a[{position}]")),
                        u32::try_from(position).expect("fixture input ordinal"),
                        crate::plan::RuntimeFunctionCaptureMode::Move,
                    )
                })
                .collect(),
            frame_layout: AwbcFrameLayoutId(0),
            blocks: AwbcTableRange::new(1, 1),
            entry_block: AwbcBlockId(1),
            flags: AwbcFunctionFlags::empty().with(AwbcFunctionFlag::Deterministic),
        },
        AwbcFunction {
            definition: crate::plan::RuntimeFunctionDefinitionIdentity::from_accepted_identity(*blake3::hash(b"crates.arcweft-core.src.awbc.product_step.tests.mark_selector_program.definition.1.v1\0").as_bytes()),
            semantic_role: crate::plan::RuntimeFunctionSemanticRole::Ordinary,
            public_id: None,
            kind: AwbcFunctionKind::LineTask,
            signature: AwbcSignatureId(0),
            type_context: None,
            input_ownership: (0..program.signatures[AwbcSignatureId(0).index()].params.len())
                .map(|position| {
                    AwbcFunctionInputOwnership::capture(
                manual_awbc_capture_origin(&format!("arcweft-core.src.awbc.product_step.tests.mark_selector_program.input-b[{position}]")),
                        u32::try_from(position).expect("fixture input ordinal"),
                        crate::plan::RuntimeFunctionCaptureMode::Move,
                    )
                })
                .collect(),
            frame_layout: AwbcFrameLayoutId(1),
            blocks: AwbcTableRange::new(2, 1),
            entry_block: AwbcBlockId(2),
            flags: AwbcFunctionFlags::empty().with(AwbcFunctionFlag::Deterministic),
        },
        AwbcFunction {
            definition: crate::plan::RuntimeFunctionDefinitionIdentity::from_accepted_identity(*blake3::hash(b"crates.arcweft-core.src.awbc.product_step.tests.mark_selector_program.definition.2.v1\0").as_bytes()),
            semantic_role: crate::plan::RuntimeFunctionSemanticRole::Ordinary,
            public_id: None,
            kind: AwbcFunctionKind::LineCancellationHandler,
            signature: AwbcSignatureId(0),
            type_context: None,
            input_ownership: (0..program.signatures[AwbcSignatureId(0).index()].params.len())
                .map(|position| {
                    AwbcFunctionInputOwnership::capture(
                manual_awbc_capture_origin(&format!("arcweft-core.src.awbc.product_step.tests.mark_selector_program.input-c[{position}]")),
                        u32::try_from(position).expect("fixture input ordinal"),
                        crate::plan::RuntimeFunctionCaptureMode::Move,
                    )
                })
                .collect(),
            frame_layout: AwbcFrameLayoutId(0),
            blocks: AwbcTableRange::new(3, 1),
            entry_block: AwbcBlockId(3),
            flags: AwbcFunctionFlags::empty().with(AwbcFunctionFlag::Deterministic),
        },
    ]);
    program.instructions.push(AwbcInstruction::LoadConst {
        dst: AwbcRegisterId(0),
        constant: AwbcConstantId(0),
    });
    program.blocks.extend([
        AwbcBlock {
            owner: AwbcFunctionId(1),
            instructions: AwbcTableRange::new(0, 0),
            terminator: AwbcTerminator::Return { value: None },
            safe_point: AwbcSafePointKind::CallableBoundary,
            source_map: None,
        },
        AwbcBlock {
            owner: AwbcFunctionId(2),
            instructions: AwbcTableRange::new(0, 1),
            terminator: AwbcTerminator::SelectDialogueResult {
                value: AwbcRegisterId(0),
            },
            safe_point: AwbcSafePointKind::CallableBoundary,
            source_map: None,
        },
        AwbcBlock {
            owner: AwbcFunctionId(3),
            instructions: AwbcTableRange::new(1, 0),
            terminator: AwbcTerminator::Return { value: None },
            safe_point: AwbcSafePointKind::CallableBoundary,
            source_map: None,
        },
    ]);
    let template = crate::runtime_id::RuntimeDialogueContentTemplateId::from_zero_based(0)
        .expect("content template identity");
    program.content_templates = vec![AwbcDialogueContentTemplate {
        id: template,
        digest: crate::entry::RuntimeDialogueContentTemplateDigest::ZERO,
        slots: Vec::new(),
        effects: Vec::new(),
    }];
    program.content_units = vec![AwbcContentUnit {
        public_id: AwbcStringId(0),
        template,
        marks: vec![crate::awbc::schema::AwbcDialogueMark {
            id: mark,
            label: AwbcStringId(1),
        }],
        effect_site_count: 0,
        line_task_group: Some(crate::awbc::schema::AwbcLineTaskGroupId(0)),
        display: None,
        source: None,
        resources: Vec::new(),
    }];
    program.line_task_nodes = vec![
        crate::awbc::schema::AwbcLineTaskNode::Sequence(vec![
            crate::awbc::schema::AwbcLineTaskNodeId(1),
        ]),
        crate::awbc::schema::AwbcLineTaskNode::Child {
            trigger: crate::awbc::schema::AwbcLineTaskTrigger::Mark(mark),
            join: crate::awbc::schema::AwbcChildJoinPolicy::Join,
            cancel: crate::awbc::schema::AwbcChildCancelPolicy::CancelAndJoin,
            scope: crate::awbc::schema::AwbcLineTaskNodeId(2),
        },
        crate::awbc::schema::AwbcLineTaskNode::Action(AwbcFunctionId(2)),
    ];
    program.line_task_groups = vec![crate::awbc::schema::AwbcLineTaskGroup {
        shared_inputs: Vec::new(),
        activation: AwbcFunctionId(1),
        result_type: AwbcTypeId(1),
        handle_sites: Vec::new(),
        root: crate::awbc::schema::AwbcLineTaskNodeId(0),
        nodes: AwbcTableRange::new(0, 3),
        cancel_handlers: vec![AwbcLineCancelHandler {
            trigger: cancellation_action,
            function: AwbcFunctionId(3),
        }],
        cleanup_completed: None,
        cleanup_cancelled: None,
        cleanup_failed: None,
        cleanup: crate::awbc::schema::AwbcLineCleanupPolicy {
            child_tasks: crate::awbc::schema::AwbcChildCleanup::Finish,
            presentation: crate::awbc::schema::AwbcPresentationCleanup::KeepRegistered,
            audio: crate::awbc::schema::AwbcAudioCleanup::KeepRegistered,
        },
    }];
    program
}

fn init_scope_defer_host_call_program() -> AwbcProgram {
    let mut program = return_program();
    program.strings = vec![
        "entry.main".to_owned(),
        "host.init".to_owned(),
        "init".to_owned(),
        "read".to_owned(),
        "post-out tail must be skipped".to_owned(),
        "std.character_dialogue".to_owned(),
        "std.line.voice_handle".to_owned(),
    ];
    program.runtime_types = vec![
        AwbcRuntimeType::unit(),
        AwbcRuntimeType::new(
            crate::pattern::RuntimeCheckedType::String.semantic_identity_digest(),
            AwbcRuntimeTypeShape::String,
        ),
        AwbcRuntimeType::new(
            RuntimeSemanticTypeId::from_bytes([0x24; 32]),
            AwbcRuntimeTypeShape::Opaque {
                producer: AwbcStringId(5),
                admission: crate::pattern::RuntimeOpaqueTypeAdmission::ExactIdentity,
                value_class: crate::value::RuntimeOpaqueValueClass::Plain,
                persistence: crate::value::RuntimeOpaquePersistence::ConstantAndSnapshot,
                arguments: Vec::new(),
            },
        ),
        AwbcRuntimeType::new(
            RuntimeSemanticTypeId::from_bytes([0x34; 32]),
            AwbcRuntimeTypeShape::Opaque {
                producer: AwbcStringId(6),
                admission: crate::pattern::RuntimeOpaqueTypeAdmission::ExactIdentity,
                value_class: crate::value::RuntimeOpaqueValueClass::AffineHandle(
                    crate::value::RuntimeHandleKind::Voice,
                ),
                persistence: crate::value::RuntimeOpaquePersistence::SnapshotOnly,
                arguments: Vec::new(),
            },
        ),
    ];
    program.signatures.extend([
        AwbcSignature {
            params: Vec::new(),
            result: Some(AwbcTypeId(1)),
            effects: AwbcEffectSetId(0),
        },
        AwbcSignature {
            params: vec![AwbcTypeId(1), AwbcTypeId(3)],
            result: Some(AwbcTypeId(0)),
            effects: AwbcEffectSetId(0),
        },
        AwbcSignature {
            params: vec![AwbcTypeId(1), AwbcTypeId(1)],
            result: None,
            effects: AwbcEffectSetId(0),
        },
    ]);
    program.signatures.push(AwbcSignature {
        params: vec![AwbcTypeId(1)],
        result: None,
        effects: AwbcEffectSetId(0),
    });
    program.constants = vec![AwbcConstant::Unit];
    let log_level = constant_string(&mut program, "info");
    let log_fallback_message = constant_string(&mut program, "fallback message");
    let log_field_name = constant_string(&mut program, "source");
    let log_field_value = constant_string(&mut program, "init");
    program.effect_plans = vec![AwbcEffectPlan {
        signature: AwbcSignatureId(3),
        capability: None,
        payload: crate::awbc::schema::AwbcEffectPayload::Log(vec![
            log_level,
            log_fallback_message,
            log_field_name,
            log_field_value,
        ]),
        resources: Vec::new(),
    }];
    program.frame_layouts.extend([
        AwbcFrameLayout {
            scopes: vec![crate::awbc::schema::AwbcScopeDefinition {
                kind: crate::scope::RuntimeScopeFrameKind::EmittedLexical,
                parent: None,
                identity: crate::scope::RuntimeScopeIdentity::Anonymous,
            }],
            slots: vec![
                AwbcFrameSlot {
                    name: None,
                    ty: AwbcTypeId(1),
                    role: AwbcFrameSlotRole::Parameter,
                    scope_depth: 0,
                },
                AwbcFrameSlot {
                    name: None,
                    ty: AwbcTypeId(1),
                    role: AwbcFrameSlotRole::Temporary,
                    scope_depth: 0,
                },
                AwbcFrameSlot {
                    name: None,
                    ty: AwbcTypeId(3),
                    role: AwbcFrameSlotRole::Temporary,
                    scope_depth: 1,
                },
            ],
            max_scope_depth: 1,
        },
        AwbcFrameLayout {
            scopes: Vec::new(),
            slots: vec![
                AwbcFrameSlot {
                    name: None,
                    ty: AwbcTypeId(1),
                    role: AwbcFrameSlotRole::Parameter,
                    scope_depth: 0,
                },
                AwbcFrameSlot {
                    name: None,
                    ty: AwbcTypeId(3),
                    role: AwbcFrameSlotRole::Parameter,
                    scope_depth: 0,
                },
                AwbcFrameSlot {
                    name: None,
                    ty: AwbcTypeId(0),
                    role: AwbcFrameSlotRole::ReturnValue,
                    scope_depth: 0,
                },
            ],
            max_scope_depth: 0,
        },
    ]);
    program.frame_layouts[1].slots.push(AwbcFrameSlot {
        name: None,
        ty: AwbcTypeId(1),
        role: AwbcFrameSlotRole::Temporary,
        scope_depth: 1,
    });
    program.frame_layouts[1].slots.push(AwbcFrameSlot {
        name: None,
        ty: AwbcTypeId(1),
        role: AwbcFrameSlotRole::Temporary,
        scope_depth: 1,
    });
    program.frame_layouts[1].slots.push(AwbcFrameSlot {
        name: None,
        ty: AwbcTypeId(0),
        role: AwbcFrameSlotRole::Temporary,
        scope_depth: 1,
    });
    program.host_calls = vec![AwbcHostCall {
        producer: crate::tests::host_producer(),
        public_id: AwbcStringId(1),
        capability: AwbcStringId(2),
        operation: AwbcStringId(3),
        contract: None,
        signature: AwbcSignatureId(1),
        mode: AwbcHostCallMode::Suspend,
        deterministic: true,
        arguments: Vec::new(),
    }];
    program.resume_points = vec![AwbcResumePoint {
        function: AwbcFunctionId(1),
        block: AwbcBlockId(2),
        frame_layout: AwbcFrameLayoutId(1),
        kind: AwbcSafePointKind::HostCall,
    }];
    program.instructions = vec![
        AwbcInstruction::EnterScope {
            scope: crate::awbc::schema::AwbcScopeId(0),
        },
        AwbcInstruction::EmitEffect {
            effect: AwbcEffectPlanId(0),
            args: vec![AwbcRegisterId(3), AwbcRegisterId(4)],
        },
        AwbcInstruction::ExecuteLineOperation {
            dst: Some(AwbcRegisterId(2)),
            operation: crate::awbc::schema::AwbcLineOperationId(0),
            args: Vec::new(),
        },
        AwbcInstruction::RegisterDefer {
            site: crate::runtime_id::RuntimeDeferSiteId::from_zero_based(0)
                .expect("first defer site"),
            outcome: crate::line_task::RuntimeDeferOutcomeFilter::Always,
            owner: crate::awbc::schema::AwbcDeferOwner::CurrentScope,
            captures: vec![AwbcRegisterId(1), AwbcRegisterId(2)],
        },
        AwbcInstruction::LoadConst {
            dst: AwbcRegisterId(5),
            constant: AwbcConstantId(0),
        },
        AwbcInstruction::CommitDialogueResult {
            source: AwbcRegisterId(5),
        },
        AwbcInstruction::Nop,
        AwbcInstruction::LoadConst {
            dst: AwbcRegisterId(2),
            constant: AwbcConstantId(0),
        },
    ];
    program.instructions.insert(
        1,
        AwbcInstruction::CopyValue {
            dst: AwbcRegisterId(3),
            src: AwbcRegisterId(1),
        },
    );
    program.instructions.insert(
        2,
        AwbcInstruction::CopyValue {
            dst: AwbcRegisterId(4),
            src: AwbcRegisterId(1),
        },
    );
    program.line_operations = vec![crate::awbc::schema::AwbcLineOperation::VoiceHandle {
        group: crate::awbc::schema::AwbcLineTaskGroupId(0),
        site: crate::awbc::schema::AwbcLineHandleSiteId(0),
        result_type: AwbcTypeId(3),
    }];
    program.functions.extend([
        AwbcFunction {
            definition: crate::plan::RuntimeFunctionDefinitionIdentity::from_accepted_identity(*blake3::hash(b"crates.arcweft-core.src.awbc.product_step.tests.init_scope_defer_host_call_program.definition.0.v1\0").as_bytes()),
            semantic_role: crate::plan::RuntimeFunctionSemanticRole::Ordinary,
            public_id: None,
            kind: AwbcFunctionKind::LineActivation,
            signature: AwbcSignatureId(4),
            type_context: None,
            input_ownership: (0..program.signatures[AwbcSignatureId(4).index()].params.len())
                .map(|position| {
                    AwbcFunctionInputOwnership::capture(
                manual_awbc_capture_origin(&format!("arcweft-core.src.awbc.product_step.tests.init_scope_defer_host_call_program.input-a[{position}]")),
                        u32::try_from(position).expect("fixture input ordinal"),
                        crate::plan::RuntimeFunctionCaptureMode::Move,
                    )
                })
                .collect(),
            frame_layout: AwbcFrameLayoutId(1),
            blocks: AwbcTableRange::new(1, 2),
            entry_block: AwbcBlockId(1),
            flags: AwbcFunctionFlags::empty().with(AwbcFunctionFlag::MaySuspend),
        },
        AwbcFunction {
            definition: crate::plan::RuntimeFunctionDefinitionIdentity::from_accepted_identity(*blake3::hash(b"crates.arcweft-core.src.awbc.product_step.tests.init_scope_defer_host_call_program.definition.1.v1\0").as_bytes()),
            semantic_role: crate::plan::RuntimeFunctionSemanticRole::Ordinary,
            public_id: None,
            kind: AwbcFunctionKind::Ordinary,
            signature: AwbcSignatureId(2),
            type_context: None,
            input_ownership: (0..program.signatures[AwbcSignatureId(2).index()].params.len())
                .map(|position| {
                    AwbcFunctionInputOwnership::capture(
                manual_awbc_capture_origin(&format!("arcweft-core.src.awbc.product_step.tests.init_scope_defer_host_call_program.input-b[{position}]")),
                        u32::try_from(position).expect("fixture input ordinal"),
                        crate::plan::RuntimeFunctionCaptureMode::Move,
                    )
                })
                .collect(),
            frame_layout: AwbcFrameLayoutId(2),
            blocks: AwbcTableRange::new(3, 1),
            entry_block: AwbcBlockId(3),
            flags: AwbcFunctionFlags::default(),
        },
    ]);
    program.blocks.extend([
        AwbcBlock {
            owner: AwbcFunctionId(1),
            instructions: AwbcTableRange::new(0, 0),
            terminator: AwbcTerminator::HostCall {
                call: AwbcHostCallId(0),
                args: Vec::new(),
                dst: Some(AwbcRegisterId(1)),
                resume: AwbcResumePointId(0),
            },
            safe_point: AwbcSafePointKind::CallableBoundary,
            source_map: None,
        },
        AwbcBlock {
            owner: AwbcFunctionId(1),
            instructions: AwbcTableRange::new(0, 9),
            terminator: AwbcTerminator::Trap {
                code: AwbcTrapCode::InternalInvariant,
                message: Some(AwbcStringId(4)),
            },
            safe_point: AwbcSafePointKind::Trap,
            source_map: None,
        },
        AwbcBlock {
            owner: AwbcFunctionId(2),
            instructions: AwbcTableRange::new(9, 2),
            terminator: AwbcTerminator::Return {
                value: Some(AwbcRegisterId(2)),
            },
            safe_point: AwbcSafePointKind::CallableBoundary,
            source_map: None,
        },
    ]);
    program.defer_sites = vec![AwbcFunctionId(2)];
    program.instructions[9] = AwbcInstruction::Drop {
        register: AwbcRegisterId(1),
        policy: crate::awbc::schema::AwbcDropPolicy::Default,
    };
    program.instructions.push(AwbcInstruction::LoadConst {
        dst: AwbcRegisterId(2),
        constant: AwbcConstantId(0),
    });
    let template = crate::runtime_id::RuntimeDialogueContentTemplateId::from_zero_based(0)
        .expect("template identity");
    program.content_templates = vec![AwbcDialogueContentTemplate {
        id: template,
        digest: crate::entry::RuntimeDialogueContentTemplateDigest::ZERO,
        slots: Vec::new(),
        effects: Vec::new(),
    }];
    program.content_units = vec![AwbcContentUnit {
        public_id: AwbcStringId(0),
        template,
        marks: Vec::new(),
        effect_site_count: 0,
        line_task_group: Some(crate::awbc::schema::AwbcLineTaskGroupId(0)),
        display: None,
        source: None,
        resources: Vec::new(),
    }];
    program.line_task_nodes = vec![crate::awbc::schema::AwbcLineTaskNode::Sequence(Vec::new())];
    program.line_task_groups = vec![crate::awbc::schema::AwbcLineTaskGroup {
        shared_inputs: Vec::new(),
        activation: AwbcFunctionId(1),
        result_type: AwbcTypeId(0),
        handle_sites: vec![crate::awbc::schema::AwbcLineHandleSite {
            source_ordinal: 0,
            kind: crate::value::RuntimeHandleKind::Voice,
            result_type: AwbcTypeId(3),
            character: None,
            scheduled_child: None,
        }],
        root: crate::awbc::schema::AwbcLineTaskNodeId(0),
        nodes: AwbcTableRange::new(0, 1),
        cancel_handlers: Vec::new(),
        cleanup_completed: None,
        cleanup_cancelled: None,
        cleanup_failed: None,
        cleanup: crate::awbc::schema::AwbcLineCleanupPolicy {
            child_tasks: crate::awbc::schema::AwbcChildCleanup::Finish,
            presentation: crate::awbc::schema::AwbcPresentationCleanup::KeepRegistered,
            audio: crate::awbc::schema::AwbcAudioCleanup::KeepRegistered,
        },
    }];
    program.canonicalize_string_table();
    program
        .verify(Default::default(), Default::default())
        .expect("Init scope-defer host-call program verifies");
    program
}

fn defer_host_call_program() -> AwbcProgram {
    let mut program = return_program();
    program.strings = vec![
        "entry.main".to_owned(),
        "defer.record".to_owned(),
        "test".to_owned(),
        "append".to_owned(),
        "first".to_owned(),
        "middle".to_owned(),
        "last".to_owned(),
        "std.character_dialogue".to_owned(),
    ];
    program.runtime_types = vec![
        AwbcRuntimeType::unit(),
        AwbcRuntimeType::new(
            crate::pattern::RuntimeCheckedType::String.semantic_identity_digest(),
            AwbcRuntimeTypeShape::String,
        ),
        AwbcRuntimeType::new(
            RuntimeSemanticTypeId::from_bytes([0x24; 32]),
            AwbcRuntimeTypeShape::Opaque {
                producer: AwbcStringId(7),
                admission: crate::pattern::RuntimeOpaqueTypeAdmission::ExactIdentity,
                value_class: crate::value::RuntimeOpaqueValueClass::Plain,
                persistence: crate::value::RuntimeOpaquePersistence::ConstantAndSnapshot,
                arguments: Vec::new(),
            },
        ),
    ];
    program.constants = vec![
        AwbcConstant::String(AwbcStringId(4)),
        AwbcConstant::String(AwbcStringId(5)),
        AwbcConstant::String(AwbcStringId(6)),
        AwbcConstant::Unit,
    ];
    program.signatures.extend([
        AwbcSignature {
            params: Vec::new(),
            result: None,
            effects: AwbcEffectSetId(0),
        },
        AwbcSignature {
            params: vec![AwbcTypeId(1)],
            result: Some(AwbcTypeId(0)),
            effects: AwbcEffectSetId(0),
        },
    ]);
    program.frame_layouts.extend([
        AwbcFrameLayout {
            scopes: Vec::new(),
            slots: vec![
                AwbcFrameSlot {
                    name: None,
                    ty: AwbcTypeId(1),
                    role: AwbcFrameSlotRole::Temporary,
                    scope_depth: 0,
                },
                AwbcFrameSlot {
                    name: None,
                    ty: AwbcTypeId(1),
                    role: AwbcFrameSlotRole::Temporary,
                    scope_depth: 0,
                },
                AwbcFrameSlot {
                    name: None,
                    ty: AwbcTypeId(1),
                    role: AwbcFrameSlotRole::Temporary,
                    scope_depth: 0,
                },
            ],
            max_scope_depth: 0,
        },
        AwbcFrameLayout {
            scopes: Vec::new(),
            slots: vec![
                AwbcFrameSlot {
                    name: None,
                    ty: AwbcTypeId(1),
                    role: AwbcFrameSlotRole::Parameter,
                    scope_depth: 0,
                },
                AwbcFrameSlot {
                    name: None,
                    ty: AwbcTypeId(0),
                    role: AwbcFrameSlotRole::ReturnValue,
                    scope_depth: 0,
                },
            ],
            max_scope_depth: 0,
        },
    ]);
    program.host_calls = vec![AwbcHostCall {
        producer: crate::tests::host_producer(),
        public_id: AwbcStringId(1),
        capability: AwbcStringId(2),
        operation: AwbcStringId(3),
        contract: None,
        signature: AwbcSignatureId(2),
        mode: AwbcHostCallMode::Suspend,
        deterministic: true,
        arguments: vec![crate::awbc::schema::AwbcHostArgument {
            name: None,
            spread: false,
        }],
    }];
    program.resume_points = vec![AwbcResumePoint {
        function: AwbcFunctionId(2),
        block: AwbcBlockId(3),
        frame_layout: AwbcFrameLayoutId(2),
        kind: AwbcSafePointKind::HostCall,
    }];
    program.instructions = vec![
        AwbcInstruction::LoadConst {
            dst: AwbcRegisterId(0),
            constant: AwbcConstantId(0),
        },
        AwbcInstruction::RegisterDefer {
            site: crate::runtime_id::RuntimeDeferSiteId::from_zero_based(0)
                .expect("first defer site"),
            outcome: crate::line_task::RuntimeDeferOutcomeFilter::Always,
            owner: crate::awbc::schema::AwbcDeferOwner::LineRoot,
            captures: vec![AwbcRegisterId(0)],
        },
        AwbcInstruction::LoadConst {
            dst: AwbcRegisterId(1),
            constant: AwbcConstantId(1),
        },
        AwbcInstruction::RegisterDefer {
            site: crate::runtime_id::RuntimeDeferSiteId::from_zero_based(1)
                .expect("middle defer site"),
            outcome: crate::line_task::RuntimeDeferOutcomeFilter::Failed,
            owner: crate::awbc::schema::AwbcDeferOwner::LineRoot,
            captures: vec![AwbcRegisterId(1)],
        },
        AwbcInstruction::LoadConst {
            dst: AwbcRegisterId(2),
            constant: AwbcConstantId(2),
        },
        AwbcInstruction::RegisterDefer {
            site: crate::runtime_id::RuntimeDeferSiteId::from_zero_based(2)
                .expect("last defer site"),
            outcome: crate::line_task::RuntimeDeferOutcomeFilter::Always,
            owner: crate::awbc::schema::AwbcDeferOwner::LineRoot,
            captures: vec![AwbcRegisterId(2)],
        },
    ];
    program.functions.extend([
        AwbcFunction {
            definition: crate::plan::RuntimeFunctionDefinitionIdentity::from_accepted_identity(*blake3::hash(b"crates.arcweft-core.src.awbc.product_step.tests.defer_host_call_program.definition.0.v1\0").as_bytes()),
            semantic_role: crate::plan::RuntimeFunctionSemanticRole::Ordinary,
            public_id: None,
            kind: AwbcFunctionKind::LineActivation,
            signature: AwbcSignatureId(1),
            type_context: None,
            input_ownership: (0..program.signatures[AwbcSignatureId(1).index()].params.len())
                .map(|position| {
                    AwbcFunctionInputOwnership::capture(
                manual_awbc_capture_origin(&format!("arcweft-core.src.awbc.product_step.tests.defer_host_call_program.input-a[{position}]")),
                        u32::try_from(position).expect("fixture input ordinal"),
                        crate::plan::RuntimeFunctionCaptureMode::Move,
                    )
                })
                .collect(),
            frame_layout: AwbcFrameLayoutId(1),
            blocks: AwbcTableRange::new(1, 1),
            entry_block: AwbcBlockId(1),
            flags: AwbcFunctionFlags::default(),
        },
        AwbcFunction {
            definition: crate::plan::RuntimeFunctionDefinitionIdentity::from_accepted_identity(*blake3::hash(b"crates.arcweft-core.src.awbc.product_step.tests.defer_host_call_program.definition.1.v1\0").as_bytes()),
            semantic_role: crate::plan::RuntimeFunctionSemanticRole::Ordinary,
            public_id: None,
            kind: AwbcFunctionKind::Ordinary,
            signature: AwbcSignatureId(2),
            type_context: None,
            input_ownership: (0..program.signatures[AwbcSignatureId(2).index()].params.len())
                .map(|position| {
                    AwbcFunctionInputOwnership::capture(
                manual_awbc_capture_origin(&format!("arcweft-core.src.awbc.product_step.tests.defer_host_call_program.input-b[{position}]")),
                        u32::try_from(position).expect("fixture input ordinal"),
                        crate::plan::RuntimeFunctionCaptureMode::Move,
                    )
                })
                .collect(),
            frame_layout: AwbcFrameLayoutId(2),
            blocks: AwbcTableRange::new(2, 2),
            entry_block: AwbcBlockId(2),
            flags: AwbcFunctionFlags::empty().with(AwbcFunctionFlag::MaySuspend),
        },
    ]);
    program.blocks.extend([
        AwbcBlock {
            owner: AwbcFunctionId(1),
            instructions: AwbcTableRange::new(0, 6),
            terminator: AwbcTerminator::Return { value: None },
            safe_point: AwbcSafePointKind::CallableBoundary,
            source_map: None,
        },
        AwbcBlock {
            owner: AwbcFunctionId(2),
            instructions: AwbcTableRange::new(6, 0),
            terminator: AwbcTerminator::HostCall {
                call: AwbcHostCallId(0),
                args: vec![AwbcRegisterId(0)],
                dst: Some(AwbcRegisterId(1)),
                resume: AwbcResumePointId(0),
            },
            safe_point: AwbcSafePointKind::CallableBoundary,
            source_map: None,
        },
        AwbcBlock {
            owner: AwbcFunctionId(2),
            instructions: AwbcTableRange::new(6, 0),
            terminator: AwbcTerminator::Return {
                value: Some(AwbcRegisterId(1)),
            },
            safe_point: AwbcSafePointKind::Return,
            source_map: None,
        },
    ]);
    program.defer_sites = vec![AwbcFunctionId(2); 3];
    let template = crate::runtime_id::RuntimeDialogueContentTemplateId::from_zero_based(0)
        .expect("template identity");
    program.content_templates = vec![AwbcDialogueContentTemplate {
        id: template,
        digest: crate::entry::RuntimeDialogueContentTemplateDigest::ZERO,
        slots: Vec::new(),
        effects: Vec::new(),
    }];
    program.content_units = vec![AwbcContentUnit {
        public_id: AwbcStringId(0),
        template,
        marks: Vec::new(),
        effect_site_count: 0,
        line_task_group: Some(crate::awbc::schema::AwbcLineTaskGroupId(0)),
        display: None,
        source: None,
        resources: Vec::new(),
    }];
    program.line_task_nodes = vec![crate::awbc::schema::AwbcLineTaskNode::Sequence(Vec::new())];
    program.line_task_groups = vec![crate::awbc::schema::AwbcLineTaskGroup {
        shared_inputs: Vec::new(),
        activation: AwbcFunctionId(1),
        result_type: AwbcTypeId(0),
        handle_sites: Vec::new(),
        root: crate::awbc::schema::AwbcLineTaskNodeId(0),
        nodes: AwbcTableRange::new(0, 1),
        cancel_handlers: Vec::new(),
        cleanup_completed: None,
        cleanup_cancelled: None,
        cleanup_failed: None,
        cleanup: crate::awbc::schema::AwbcLineCleanupPolicy {
            child_tasks: crate::awbc::schema::AwbcChildCleanup::CancelAndJoin,
            presentation: crate::awbc::schema::AwbcPresentationCleanup::DropRegistered,
            audio: crate::awbc::schema::AwbcAudioCleanup::StopRegistered,
        },
    }];
    program.canonicalize_string_table();
    program
        .verify(Default::default(), Default::default())
        .expect("deferred host-call program verifies");
    program
}

fn test_flow_binding() -> AwbcFlowBinding {
    AwbcFlowBinding {
        flow: crate::plan::FlowRuntimeId::from_checked_declaration_digest([0x51; 32], "flow.main")
            .expect("test Flow identity is valid"),
        function: AwbcFunctionId(0),
    }
}

fn test_flow_executable() -> AwbcFlowExecutable {
    AwbcFlowExecutable {
        metadata: RuntimeFlowExecutable {
            flow: test_flow_binding().flow,
            contract: FlowContractHash::from_bytes([0x5a; 32]),
            controller: None,
        },
        function: AwbcFunctionId(0),
    }
}

#[test]
fn deferred_host_call_rollback_reclaims_its_task_receipt_and_issue_sequence() {
    let mut executor = AwbcProductStepExecutor::for_entry(host_call_program(), AwbcEntryId(0), 64)
        .expect("host-call product executor starts");
    let before = product_snapshot(&executor);
    let mut journal = super::DeferredChildResumeJournal::capture(&executor);
    let (abandoned, request) = executor
        .issue_deferred_host_call(AwbcHostCallId(0), &[], &mut journal)
        .unwrap();
    assert_eq!(executor.need_producers.task_admissions().count(), 1);
    assert_eq!(
        abandoned.correlation,
        request.submission().handle().correlation
    );
    journal.rollback(&mut executor);
    assert_eq!(product_snapshot(&executor), before);

    let mut retry = super::DeferredChildResumeJournal::capture(&executor);
    let (pending, request) = executor
        .issue_deferred_host_call(AwbcHostCallId(0), &[], &mut retry)
        .unwrap();
    assert_eq!(pending, abandoned);
    assert_eq!(executor.need_producers.task_admissions().count(), 1);
    assert_eq!(
        pending.correlation,
        request.submission().handle().correlation
    );
}

#[test]
fn host_call_request_and_result_resume_at_runtime_step_boundary() {
    let mut executor = AwbcProductStepExecutor::for_entry(host_call_program(), AwbcEntryId(0), 64)
        .expect("host-call product executor starts");

    let first = executor.step(RuntimeStepInput::default(), RuntimeStepOptions::default());

    assert_eq!(first.output.requests.host_calls.len(), 1);
    let request = &first.output.requests.host_calls[0];
    assert_eq!(request.id, RuntimeHostCallId("host.probe".to_owned()));
    assert_eq!(request.public_id(), "probe.read");
    assert_eq!(request.capability(), "probe");
    assert_eq!(request.operation(), "read");
    assert_eq!(request.args(), Vec::<RuntimePayload>::new());
    assert_eq!(request.mode, RuntimeHostCallMode::Suspend);
    assert!(request.deterministic);
    assert_eq!(first.stop_reason, RuntimeStepStopReason::Output);

    let saved = AwbcProductExecutorSaveSnapshot::from_live(
        &product_snapshot(&executor),
        executor.admitted_program(),
    )
    .unwrap();
    let wire = serde_json::to_value(&saved).unwrap();
    let cold =
        || AwbcProductStepExecutor::for_entry(host_call_program(), AwbcEntryId(0), 64).unwrap();
    let mut restored = cold()
        .restore_inert_snapshot_owned(serde_json::from_value(wire.clone()).unwrap())
        .unwrap();
    let wrong_id = RuntimeHostCallId("unissued.probe".to_owned());
    let fake = restored.step(
        RuntimeStepInput {
            host_call_results: vec![RuntimeHostCallResult {
                id: wrong_id.clone(),
                outcome: Ok(RuntimePayload(RuntimeValue::String("unissued".into()))),
            }],
            ..RuntimeStepInput::default()
        },
        RuntimeStepOptions::default(),
    );
    assert_eq!(fake.stats.executed_ops, 0);
    assert_eq!(
        fake.fiber_status,
        FlowFiberStatus::HostCall(crate::engine::HostCallState::observed(request.id.clone()))
    );

    let mut fabricated_id = wire.clone();
    fabricated_id["pending_host_call"]["id"] = serde_json::json!(wrong_id);
    assert!(serde_json::from_value::<AwbcProductExecutorSaveSnapshot>(fabricated_id).is_err());
    let edits: [(&str, fn(&mut AwbcProductExecutorSaveSnapshot)); 5] = [
        (
            "pending receipt removed",
            |image: &mut AwbcProductExecutorSaveSnapshot| image.pending_host_call = None,
        ),
        (
            "issue sequence altered",
            |image: &mut AwbcProductExecutorSaveSnapshot| {
                image.pending_host_call.as_mut().unwrap().sequence = 1;
                image.next_host_call_sequence = 2;
            },
        ),
        (
            "frontier rewound",
            |image: &mut AwbcProductExecutorSaveSnapshot| image.next_host_call_sequence = 0,
        ),
        (
            "accepted task removed",
            |image: &mut AwbcProductExecutorSaveSnapshot| {
                image.need_producers.task_admissions.clear()
            },
        ),
        (
            "accepted task and its allocation removed",
            |image: &mut AwbcProductExecutorSaveSnapshot| image.need_producers = Default::default(),
        ),
    ];
    for (label, edit) in edits {
        let mut image = saved.clone();
        edit(&mut image);
        let image = serde_json::from_slice(&serde_json::to_vec(&image).unwrap()).unwrap();
        let original = cold();
        let before = product_snapshot(&original);
        let (original, _) = original
            .restore_inert_snapshot_owned(image)
            .expect_err(label);
        assert_eq!(product_snapshot(&original), before, "{label}");
    }

    let second = restored.step(
        RuntimeStepInput {
            host_call_results: vec![RuntimeHostCallResult {
                id: request.id.clone(),
                outcome: Ok(RuntimePayload(RuntimeValue::String("host-ok".to_owned()))),
            }],
            ..RuntimeStepInput::default()
        },
        RuntimeStepOptions::default(),
    );

    assert!(second.output.requests.host_calls.is_empty());
    assert_eq!(second.fiber_status, FlowFiberStatus::Running);

    let third = restored.step(RuntimeStepInput::default(), RuntimeStepOptions::default());
    assert!(
        third
            .output
            .flow_events
            .contains(&crate::plan::FlowEvent::Return {
                value: "host-ok".to_owned()
            })
    );
    assert_eq!(
        third.fiber_status,
        FlowFiberStatus::Done(FlowExit::Return("host-ok".to_owned()))
    );
}

#[test]
fn queued_host_reply_keeps_its_receipt_across_a_zero_operation_step_and_restore() {
    let cold =
        || AwbcProductStepExecutor::for_entry(host_call_program(), AwbcEntryId(0), 64).unwrap();
    let mut executor = cold();
    let issued = executor.step(RuntimeStepInput::default(), RuntimeStepOptions::default());
    let [request] = issued.output.requests.host_calls.as_slice() else {
        panic!("the original call must issue exactly once");
    };
    let good = RuntimeHostCallResult {
        id: request.id.clone(),
        outcome: Ok(RuntimePayload(RuntimeValue::String("latched".into()))),
    };
    let unknown = RuntimeHostCallResult {
        id: RuntimeHostCallId("unissued.probe".into()),
        outcome: Ok(RuntimePayload(RuntimeValue::String("unissued".into()))),
    };
    let before = product_snapshot(&executor);
    let mut invalid = vec![good.clone(), unknown.clone()];
    assert!(executor.queue_host_call_results(&mut invalid).is_err());
    assert_eq!(invalid, [good.clone(), unknown]);
    assert_eq!(product_snapshot(&executor), before);

    let mut replies = vec![good];
    executor.queue_host_call_results(&mut replies).unwrap();
    assert!(replies.is_empty());
    assert!(!executor.has_unanswered_host_calls());
    let buffered = product_snapshot(&executor);
    let stopped = executor.step(
        RuntimeStepInput::default(),
        RuntimeStepOptions {
            budget: crate::step::RuntimeStepBudget { max_ops: 0 },
            ..RuntimeStepOptions::default()
        },
    );
    assert_eq!(stopped.stats.executed_ops, 0);
    assert_eq!(stopped.fiber_status, issued.fiber_status);
    assert!(stopped.output.requests.host_calls.is_empty());
    assert_eq!(product_snapshot(&executor), buffered);

    let image =
        AwbcProductExecutorSaveSnapshot::from_live(&buffered, executor.admitted_program()).unwrap();
    let wire = serde_json::to_vec(&image).unwrap();
    let mut restored = cold()
        .restore_inert_snapshot_owned(serde_json::from_slice(&wire).unwrap())
        .unwrap();
    assert_eq!(product_snapshot(&restored), buffered);
    let resumed = restored.step(RuntimeStepInput::default(), RuntimeStepOptions::default());
    assert!(resumed.output.requests.host_calls.is_empty());
    assert_eq!(resumed.fiber_status, FlowFiberStatus::Running);
    let done = restored.step(RuntimeStepInput::default(), RuntimeStepOptions::default());
    assert_eq!(
        done.fiber_status,
        FlowFiberStatus::Done(FlowExit::Return("latched".into()))
    );
}

#[test]
fn host_suspension_admits_original_site_and_arguments_before_restore() {
    use crate::awbc::fiber::{FiberResumeTarget, FiberStateError, FiberSuspensionReason};
    use crate::value::AwbcRuntimeValueSnapshot;

    let mut program = host_call_program();
    program.signatures.push(AwbcSignature {
        params: vec![AwbcTypeId(1)],
        ..program.signatures[0].clone()
    });
    program.host_calls[0].signature = AwbcSignatureId(1);
    program.host_calls[0].arguments.push(AwbcHostArgument {
        name: None,
        spread: false,
    });
    let argument_slot = AwbcFrameSlot {
        role: AwbcFrameSlotRole::Temporary,
        ..program.frame_layouts[0].slots[0].clone()
    };
    program.frame_layouts[0].slots.push(argument_slot);
    program
        .constants
        .push(AwbcConstant::String(AwbcStringId(1)));
    program.instructions.push(AwbcInstruction::LoadConst {
        dst: AwbcRegisterId(1),
        constant: AwbcConstantId(0),
    });
    program.blocks[0].instructions = AwbcTableRange::new(0, 1);
    let AwbcTerminator::HostCall { args, .. } = &mut program.blocks[0].terminator else {
        panic!("host-call fixture terminator");
    };
    args.push(AwbcRegisterId(1));
    let mut executor = AwbcProductStepExecutor::for_entry(program, AwbcEntryId(0), 64)
        .expect("typed host-call executor starts");
    let initialized = executor.step(RuntimeStepInput::default(), RuntimeStepOptions::default());
    assert_eq!(initialized.stop_reason, RuntimeStepStopReason::OneOp);
    assert_eq!(initialized.stats.executed_ops, 1);
    let output = executor.step(RuntimeStepInput::default(), RuntimeStepOptions::default());
    assert_eq!(output.output.requests.host_calls.len(), 1, "{output:?}");
    assert_eq!(
        output.output.requests.host_calls[0].args(),
        vec![RuntimePayload(RuntimeValue::String("host.probe".into()))]
    );
    let owner = crate::task::RuntimeProgramOwner::Awbc(executor.program_arc());
    let before = product_snapshot(&executor);
    let encoded = serde_json::to_vec(&before.fiber).expect("private inert grammar serializes");
    let decoded: AwbcFiberStateSnapshot = serde_json::from_slice(&encoded).expect("inert codec");
    assert!(decoded.into_live_for_program(&owner).is_ok());

    let mut saved =
        AwbcProductExecutorSaveSnapshot::from_live(&before, executor.admitted_program()).unwrap();
    let FiberSuspensionReason::HostCall { args, .. } =
        &mut saved.fiber.suspension.as_mut().unwrap().reason
    else {
        panic!("AWBC is waiting for the issued host call");
    };
    args[0] = AwbcRuntimeValueSnapshot::String("same type, different argument".into());
    let saved = serde_json::from_slice(&serde_json::to_vec(&saved).unwrap()).unwrap();
    let (recovered, error) = executor.restore_inert_snapshot_owned(saved).unwrap_err();
    executor = recovered;
    assert_eq!(
        error,
        AwbcProductStepBuildError::HostCallReceipt {
            call: before.pending_host_call.expect("pending call").call
        }
    );
    assert_eq!(product_snapshot(&executor), before);

    for corruption in 0..4 {
        let mut snapshot = product_snapshot(&executor);
        let suspension = snapshot
            .fiber
            .suspension
            .as_mut()
            .expect("host is suspended");
        match corruption {
            0 => {
                let FiberSuspensionReason::HostCall { args, .. } = &mut suspension.reason else {
                    panic!("original host-call reason");
                };
                args[0] = AwbcRuntimeValueSnapshot::Bool(true);
            }
            1 => suspension.reason = FiberSuspensionReason::BudgetYield,
            2 => suspension.resume = FiberResumeTarget::Exact(snapshot.fiber.cursor),
            3 => {
                let FiberSuspensionReason::HostCall { destination, .. } = &mut suspension.reason
                else {
                    panic!("original host-call reason");
                };
                *destination = Some(AwbcRegisterId(1));
            }
            _ => unreachable!(),
        }
        let encoded = serde_json::to_vec(&snapshot.fiber).expect("forged inert payload encodes");
        let decoded: AwbcFiberStateSnapshot =
            serde_json::from_slice(&encoded).expect("inert codec");
        let error = decoded
            .into_live_for_program(&owner)
            .expect_err("original admission rejects forgery");
        if corruption == 0 {
            assert!(matches!(
                error,
                crate::value::AwbcRuntimeValueSnapshotError::ProgramType(_)
            ));
        } else {
            assert_eq!(
                error,
                crate::value::AwbcRuntimeValueSnapshotError::from(FiberStateError::InvalidFrame)
            );
        }
        let (recovered, _) = executor.restore_snapshot_owned(snapshot).unwrap_err();
        executor = recovered;
        assert_eq!(
            product_snapshot(&executor),
            before,
            "restore preserves the complete executor"
        );
    }
}

#[test]
fn raw_host_result_must_match_pending_signature_even_when_discarded() {
    let mut program = host_call_program();
    let AwbcTerminator::HostCall { dst, .. } = &mut program.blocks[0].terminator else {
        panic!("host-call fixture terminator");
    };
    *dst = None;
    program.signatures[0].result = None;
    program.blocks[1].terminator = AwbcTerminator::Return { value: None };
    let mut executor = AwbcProductStepExecutor::for_entry(program, AwbcEntryId(0), 64)
        .expect("host-call product executor starts");
    let first = executor.step(RuntimeStepInput::default(), RuntimeStepOptions::default());
    let id = first.output.requests.host_calls[0].id.clone();
    let second = executor.step(
        RuntimeStepInput {
            host_call_results: vec![RuntimeHostCallResult {
                id,
                outcome: Ok(RuntimePayload(RuntimeValue::Bool(true))),
            }],
            ..RuntimeStepInput::default()
        },
        RuntimeStepOptions::default(),
    );
    assert!(matches!(second.fiber_status, FlowFiberStatus::Failed(_)));
    assert!(!second.output.diagnostics.is_empty());
    assert!(second.output.flow_events.is_empty());
}

#[test]
fn ready_direct_need_returns_its_payload_unchanged_in_the_same_step() {
    let expected = RuntimeValue::String("profile-ready".to_owned());
    let (mut executor, input) = direct_need_executor_and_input(vec![runtime_need_state(
        0,
        Need::Ready(RuntimePayload(RuntimeValue::String(
            "profile-ready".to_owned(),
        ))),
    )]);

    let result = executor.step(input, direct_need_step_options());

    assert_eq!(
        executor.fiber.terminal,
        Some(FiberTerminalValue::Returned(Some(expected.clone())))
    );
    assert_eq!(
        executor.fiber.return_summary.as_deref(),
        Some(crate::value::runtime_value_label(&expected).as_str())
    );
    assert_eq!(result.stop_reason, RuntimeStepStopReason::Done);
    assert_eq!(result.stats.need_states_in, 1);
    assert!(result.output.requests.tasks.is_empty());
    assert!(result.output.flow_events.iter().any(|event| matches!(
        event,
        crate::plan::FlowEvent::AwaitStarted { need, task: None }
            if *need == direct_need_handle(&direct_need_program()).need_id()
    )));
    assert!(result.output.flow_events.iter().any(|event| matches!(
        event,
        crate::plan::FlowEvent::AwaitReady { need, .. } if *need == direct_need_handle(&direct_need_program()).need_id()
    )));
    assert!(
        result
            .output
            .flow_events
            .iter()
            .all(|event| !matches!(event, crate::plan::FlowEvent::AwaitProgress { .. }))
    );
}

#[test]
fn direct_need_parameter_rejects_string_surrogate_and_zero_identity() {
    assert!(
        AwbcProductStepExecutor::for_function_invocation(
            direct_need_program(),
            AwbcEntryId(0),
            AwbcFunctionId(0),
            [RuntimeFlowParameterBinding {
                parameter: crate::entry::FlowParameterCoordinate::from_position(0),
                value: RuntimeValue::String("need.profile".to_owned())
            }],
            64
        )
        .is_err()
    );
    assert!(
        serde_json::from_value::<crate::task::NeedId>(serde_json::json!(vec![0_u8; 32])).is_err()
    );
}

#[test]
fn ready_result_error_payload_is_resumed_without_trapping() {
    let expected = RuntimeValue::result_err(RuntimeValue::String("profile-error".to_owned()));
    let (mut executor, input) = direct_need_executor_and_input(vec![runtime_need_state(
        0,
        Need::Ready(RuntimePayload(expected.clone())),
    )]);

    let result = executor.step(input, direct_need_step_options());

    assert_eq!(
        executor.fiber.terminal,
        Some(FiberTerminalValue::Returned(Some(expected.clone())))
    );
    assert_eq!(
        executor.fiber.return_summary.as_deref(),
        Some(crate::value::runtime_value_label(&expected).as_str())
    );
    assert_eq!(result.stop_reason, RuntimeStepStopReason::Done);
    assert!(result.output.diagnostics.is_empty());
    assert!(result.output.requests.tasks.is_empty());
}

#[test]
fn ready_need_payload_must_match_the_selected_item_type() {
    let (mut executor, input) = typed_direct_need_executor_and_input(vec![runtime_need_state(
        0,
        Need::Ready(RuntimePayload(RuntimeValue::Bool(true))),
    )]);

    let result = executor.step(input, direct_need_step_options());

    assert_eq!(result.stop_reason, RuntimeStepStopReason::Failed);
    assert!(matches!(
        executor.fiber.terminal,
        Some(FiberTerminalValue::Trapped(ref trap))
            if trap.code == crate::awbc::schema::AwbcTrapCode::HostAbiMismatch
    ));
    assert!(
        result
            .output
            .flow_events
            .iter()
            .all(|event| !matches!(event, crate::plan::FlowEvent::AwaitReady { .. }))
    );
}

#[test]
fn need_await_snapshot_retains_and_validates_selected_item_type() {
    let (mut executor, input) = typed_direct_need_executor_and_input(vec![runtime_need_state(
        0,
        Need::Pending(Progress::new(0.5).expect("fixture progress is valid")),
    )]);
    let result = executor.step(input, direct_need_step_options());
    assert_eq!(result.stop_reason, RuntimeStepStopReason::Output);

    let mut tampered = product_snapshot(&executor);
    assert!(matches!(
        tampered
            .fiber
            .suspension
            .as_ref()
            .map(|suspension| &suspension.reason),
        Some(crate::awbc::fiber::FiberSuspensionReason::Await {
            target: crate::awbc::fiber::FiberAwaitTarget::Need {
                item_type: AwbcTypeId(2),
                ..
            },
            ..
        })
    ));

    let Some(crate::awbc::fiber::FiberSuspension {
        reason:
            crate::awbc::fiber::FiberSuspensionReason::Await {
                target: crate::awbc::fiber::FiberAwaitTarget::Need { item_type, .. },
                ..
            },
        ..
    }) = tampered.fiber.suspension.as_mut()
    else {
        panic!("typed Need remains suspended");
    };
    *item_type = AwbcTypeId(1);
    let (executor, _) = executor.restore_snapshot_owned(tampered).unwrap_err();

    let snapshot = product_snapshot(&executor);
    let saved = AwbcProductExecutorSaveSnapshot::from_live(&snapshot, executor.admitted_program())
        .expect("typed Need suspension saves");
    let encoded = serde_json::to_string(&saved).expect("typed Need suspension serializes");
    let decoded: AwbcProductExecutorSaveSnapshot =
        serde_json::from_str(&encoded).expect("typed Need suspension restores");
    let restored = decoded
        .into_live_for_program(executor.admitted_program())
        .expect("typed Need suspension converts to live state");
    assert_eq!(restored.fiber, snapshot.fiber);
}

#[test]
fn unresolved_direct_need_blocks_without_inventing_a_task_request() {
    let unresolved = [
        Need::NotStarted,
        Need::Pending(Progress::new(0.5).expect("fixture progress is valid")),
    ];
    for state in unresolved {
        let is_pending = matches!(&state, Need::Pending(_));
        let (mut executor, input) =
            direct_need_executor_and_input(vec![runtime_need_state(0, state)]);

        let result = executor.step(input, direct_need_step_options());

        assert!(matches!(
            &result.fiber_status,
            FlowFiberStatus::NeedWaiting(state) if state.handle.need_id() == direct_need_handle(&direct_need_program()).need_id()
        ));
        assert_eq!(result.stop_reason, RuntimeStepStopReason::Output);
        assert!(result.output.requests.tasks.is_empty());
        assert!(result.output.flow_events.iter().any(|event| matches!(
            event,
            crate::plan::FlowEvent::AwaitStarted { need, task: None }
                if *need == direct_need_handle(&direct_need_program()).need_id()
        )));
        if is_pending {
            assert!(result.output.flow_events.iter().any(|event| matches!(
                event,
                crate::plan::FlowEvent::AwaitProgress { need, .. }
                    if *need == direct_need_handle(&direct_need_program()).need_id()
            )));
        }
    }
}

#[test]
fn cancelled_direct_need_unwinds_to_a_terminal_fiber() {
    let (mut executor, input) =
        direct_need_executor_and_input(vec![runtime_need_state(0, Need::Cancelled)]);

    let result = executor.step(input, direct_need_step_options());

    assert_eq!(executor.fiber.terminal, Some(FiberTerminalValue::Cancelled));
    assert_eq!(result.stop_reason, RuntimeStepStopReason::Done);
    assert!(result.output.requests.tasks.is_empty());
    assert!(result.output.diagnostics.is_empty());
}

#[test]
fn direct_need_uses_the_first_terminal_sequence() {
    let expected = RuntimeValue::String("first".to_owned());
    let states = vec![
        runtime_need_state(
            2,
            Need::Ready(RuntimePayload(RuntimeValue::String("late".to_owned()))),
        ),
        runtime_need_state(0, Need::NotStarted),
        runtime_need_state(
            1,
            Need::Ready(RuntimePayload(RuntimeValue::String("first".to_owned()))),
        ),
    ];
    let (mut executor, input) = direct_need_executor_and_input(states);

    let result = executor.step(input, direct_need_step_options());

    assert_eq!(
        executor.fiber.terminal,
        Some(FiberTerminalValue::Returned(Some(expected.clone())))
    );
    assert_eq!(
        executor.fiber.return_summary.as_deref(),
        Some(crate::value::runtime_value_label(&expected).as_str())
    );
    assert_eq!(result.stats.need_states_in, 3);
    assert!(result.output.requests.tasks.is_empty());
}

#[test]
fn restartable_need_save_restore_reensures_exact_launch_and_accepts_next_revision() {
    let generation = GenerationId::new(7);
    let program = std::sync::Arc::new(need_producer_program(AwbcTaskRestartPolicy::Restartable));
    let mut executor = AwbcProductStepExecutor::for_entry_arc_with_generation(
        std::sync::Arc::clone(&program),
        AwbcEntryId(0),
        64,
        generation,
    )
    .expect("Restartable Need producer verifies");

    let start = executor.step(
        RuntimeStepInput::default(),
        RuntimeStepOptions {
            max_new_task_requests: 1,
            ..RuntimeStepOptions::default()
        },
    );
    assert_eq!(start.output.requests.tasks.len(), 1);
    let task_spec = start.output.requests.tasks[0].clone();
    let need = executor
        .recoverable_dispatches()
        .into_iter()
        .find(|dispatch| dispatch.submission.task_id() == task_spec.task_id())
        .expect("accepted producer is visible to dispatch projection")
        .submission
        .handle()
        .correlation
        .need;

    for (revision, amount) in [(1, 0.25), (2, 0.5)] {
        let progress = producer_task_event(
            generation,
            task_spec.handle().correlation,
            revision,
            TaskEventKind::Progress(Progress::new(amount).expect("progress is valid")),
        );
        let step = executor.step(
            RuntimeStepInput {
                task_events: vec![progress.into()],
                ..RuntimeStepInput::default()
            },
            RuntimeStepOptions::default(),
        );
        assert!(step.output.flow_events.iter().any(|event| matches!(
            event,
            crate::plan::FlowEvent::AwaitProgress { need: observed, .. }
                if observed == &need
        )));
        assert!(matches!(step.fiber_status, FlowFiberStatus::NeedWaiting(_)));
    }

    let live = executor
        .snapshot_for_save()
        .expect("Restartable in-flight Need can be saved");
    let saved = AwbcProductExecutorSaveSnapshot::from_live(&live, executor.admitted_program())
        .expect("Restartable Need snapshot serializes");
    let mut wrong_source = live.clone();
    let source_key = wrong_source
        .need_publications
        .keys()
        .find(|(_, observed)| observed.need == need)
        .copied()
        .expect("local Await retains its observed Host cursor");
    wrong_source.need_publications.insert(
        source_key,
        crate::task::RuntimeNeedPublicationCursor::Program(
            crate::task::ProgramTaskValuePhase::Terminal,
        ),
    );
    let (executor, error) = executor
        .restore_snapshot_owned(wrong_source)
        .expect_err("an inert Host observation cannot claim Program custody");
    assert!(matches!(
        error,
        AwbcProductStepBuildError::RestoreSnapshot { .. }
    ));
    let mut future_observation = live;
    let observation_key = future_observation
        .need_publications
        .keys()
        .find(|(_, observed)| observed.need == need)
        .copied()
        .expect("local Await retains its observed Need cursor");
    let crate::task::RuntimeNeedPublicationCursor::Task(accepted) =
        future_observation.need_publications[&observation_key]
    else {
        panic!("this Host Need retains its external publication frontier")
    };
    future_observation.need_publications.insert(
        observation_key,
        crate::task::RuntimeNeedPublicationCursor::Task(crate::task::TaskPublicationCursor {
            logical_epoch: accepted.logical_epoch,
            sequence: TaskSequence(3),
        }),
    );
    let (executor, error) = executor
        .restore_snapshot_owned(future_observation)
        .expect_err("a waiter cannot claim a producer revision it has not accepted");
    assert!(matches!(
        error,
        AwbcProductStepBuildError::RestoreSnapshot { .. }
    ));
    assert!(executor.recoverable_dispatches().iter().any(|dispatch| {
        dispatch.submission.task_id() == task_spec.task_id()
            && matches!(
                dispatch.publication,
                Some(crate::task::TaskPublicationCursor { sequence, .. }) if sequence.0 == 2
            )
    }));
    let encoded = serde_json::to_string(&saved).expect("save snapshot serializes");
    let decoded: AwbcProductExecutorSaveSnapshot =
        serde_json::from_str(&encoded).expect("save snapshot decodes");
    let restored_live = decoded
        .into_live_for_program(executor.admitted_program())
        .expect("verified program and typed producer snapshot restore");
    let mut restored = AwbcProductStepExecutor::for_entry_arc_with_generation(
        std::sync::Arc::clone(&program),
        AwbcEntryId(0),
        64,
        generation,
    )
    .expect("restore executor starts");
    restored = restored
        .restore_snapshot_owned(restored_live)
        .expect("Restartable launch and publication revision restore");
    assert!(restored.recoverable_dispatches().iter().any(|dispatch| {
        dispatch.submission.task_id() == task_spec.task_id() && dispatch.needs_reensure
    }));

    let reensure = restored.step(
        RuntimeStepInput::default(),
        RuntimeStepOptions {
            max_new_task_requests: 0,
            ..RuntimeStepOptions::default()
        },
    );
    assert_eq!(reensure.output.requests.tasks, vec![task_spec.clone()]);
    assert!(
        restored
            .recoverable_dispatches()
            .iter()
            .all(|dispatch| !dispatch.needs_reensure)
    );

    let ready = producer_task_event(
        generation,
        task_spec.handle().correlation,
        3,
        TaskEventKind::Ready(RuntimePayload(RuntimeValue::String("ready".to_owned()))),
    );
    let completed = restored.step(
        RuntimeStepInput {
            task_events: vec![ready.into()],
            ..RuntimeStepInput::default()
        },
        RuntimeStepOptions::default(),
    );
    assert_eq!(completed.stop_reason, RuntimeStepStopReason::OneOp);
    assert!(completed.output.flow_events.iter().any(|event| matches!(
        event,
        crate::plan::FlowEvent::AwaitReady { need: observed, value }
            if observed == &need
                && value.as_ref().is_some_and(|payload| {
                    payload.value() == &RuntimeValue::String("ready".to_owned())
                })
    )));
    let finished = restored.step(RuntimeStepInput::default(), RuntimeStepOptions::default());
    assert_eq!(finished.stop_reason, RuntimeStepStopReason::Done);
}

#[test]
fn must_be_quiescent_need_save_returns_typed_defer() {
    let generation = GenerationId::new(7);
    let mut executor = AwbcProductStepExecutor::for_entry_arc_with_generation(
        std::sync::Arc::new(need_producer_program(
            AwbcTaskRestartPolicy::MustBeQuiescent,
        )),
        AwbcEntryId(0),
        64,
        generation,
    )
    .expect("MustBeQuiescent Need producer verifies");
    let started = executor.step(
        RuntimeStepInput::default(),
        RuntimeStepOptions {
            max_new_task_requests: 1,
            ..RuntimeStepOptions::default()
        },
    );
    let need = *executor
        .need_producers
        .launches()
        .next()
        .expect("Need producer was admitted")
        .need();
    assert_eq!(started.output.requests.tasks.len(), 1);
    assert_eq!(
        executor.snapshot_for_save(),
        Err(super::AwbcProductSaveError::NeedsQuiescence { needs: vec![need] })
    );
}

#[test]
fn ready_need_producer_payload_is_checked_before_publication_and_on_restore() {
    let generation = GenerationId::new(7);
    let program = std::sync::Arc::new(need_producer_program(AwbcTaskRestartPolicy::Restartable));
    let mut rejected = AwbcProductStepExecutor::for_entry_arc_with_generation(
        std::sync::Arc::clone(&program),
        AwbcEntryId(0),
        64,
        generation,
    )
    .expect("Restartable Need producer verifies");
    let started = rejected.step(
        RuntimeStepInput::default(),
        RuntimeStepOptions {
            max_new_task_requests: 1,
            ..RuntimeStepOptions::default()
        },
    );
    let task = started.output.requests.tasks[0].clone();
    let invalid_ready = producer_task_event(
        generation,
        task.handle().correlation,
        1,
        TaskEventKind::Ready(RuntimePayload(RuntimeValue::Bool(true))),
    );
    let failed = rejected.step(
        RuntimeStepInput {
            task_events: vec![invalid_ready.into()],
            ..RuntimeStepInput::default()
        },
        RuntimeStepOptions::default(),
    );
    assert_eq!(failed.stop_reason, RuntimeStepStopReason::Failed);
    assert!(
        failed
            .output
            .flow_events
            .iter()
            .all(|event| !matches!(event, crate::plan::FlowEvent::AwaitReady { .. }))
    );
    let launch = rejected
        .need_producers
        .launches()
        .next()
        .expect("invalid Ready does not remove the producer");
    assert_eq!(
        launch.state(),
        &crate::task::RuntimeNeedProducerState::NotStarted
    );
    assert!(launch.publication().is_none());
    assert!(!launch.task_terminal());

    let mut accepted = AwbcProductStepExecutor::for_entry_arc_with_generation(
        std::sync::Arc::clone(&program),
        AwbcEntryId(0),
        64,
        generation,
    )
    .expect("second Need producer verifies");
    let started = accepted.step(
        RuntimeStepInput::default(),
        RuntimeStepOptions {
            max_new_task_requests: 1,
            ..RuntimeStepOptions::default()
        },
    );
    let task = started.output.requests.tasks[0].clone();
    let valid_ready = producer_task_event(
        generation,
        task.handle().correlation,
        1,
        TaskEventKind::Ready(RuntimePayload(RuntimeValue::String("ready".to_owned()))),
    );
    accepted.step(
        RuntimeStepInput {
            task_events: vec![valid_ready.into()],
            ..RuntimeStepInput::default()
        },
        RuntimeStepOptions {
            mode: crate::step::RuntimeStepMode::Drain,
            ..RuntimeStepOptions::default()
        },
    );
    let original = product_snapshot(&accepted);
    let mut forged = original.clone();
    forged.need_producers.launches[0].state = crate::task::RuntimeNeedProducerState::Ready(
        crate::value::AwbcRuntimeValueSnapshot::Bool(true),
    );
    let (accepted, error) = accepted
        .restore_snapshot_owned(forged)
        .expect_err("restored Ready payload must match its selected Need<T>");
    let AwbcProductStepBuildError::RestoreValue(error) = error else {
        panic!("unexpected restore rejection: {error:?}");
    };
    let crate::value::AwbcRuntimeValueSnapshotError::ProgramType(source) = *error else {
        panic!("expected a typed payload rejection: {error:?}");
    };
    assert!(
        matches!(*source, crate::program_types::RuntimeProgramTypeError::AwbcValue(ref cause)
        if matches!(**cause, crate::awbc::value_admission::AwbcValueAdmissionError::Value {
            ty: AwbcTypeId(1), source: crate::entry::RuntimeSchemaError::Type { actual: "bool", .. }
        })),
        "{source:?}"
    );
    assert_eq!(product_snapshot(&accepted), original);
}

#[test]
fn await_many_input_take_requires_genuine_source_and_preserves_the_frame_on_rejection() {
    let mut raw = await_many_product_program();
    raw.original_source = None;
    let mut executor = await_many_executor(&raw, await_many_items(), GenerationId::new(7));
    let owner = crate::task::RuntimeProgramOwner::Awbc(executor.program.program_arc());
    let before = AwbcFiberStateSnapshot::from_live(
        &executor.fiber,
        &mut crate::value::RuntimeRetainedValueAdmission::for_program(
            (owner).clone(),
            crate::entry::RuntimeSchemaLimits::engine_default(),
        ),
    )
    .unwrap();
    let program = executor.program.clone();
    assert!(
        executor
            .fiber
            .active_frame_mut()
            .unwrap()
            .take_await_many_inputs(
                &program,
                crate::awbc::schema::AwbcTaskPlanId(0),
                AwbcRegisterId(0),
            )
            .is_err()
    );
    assert_eq!(
        AwbcFiberStateSnapshot::from_live(
            &executor.fiber,
            &mut crate::value::RuntimeRetainedValueAdmission::for_program(
                (owner).clone(),
                crate::entry::RuntimeSchemaLimits::engine_default()
            )
        )
        .unwrap(),
        before
    );
    let output = executor.step(RuntimeStepInput::default(), RuntimeStepOptions::default());
    assert!(matches!(output.fiber_status, FlowFiberStatus::Failed(_)));
    assert_eq!(output.output.requests.tasks, []);
}

#[test]
fn await_many_product_templates_resolve_their_genuine_original_source() {
    let program = await_many_product_program();
    let executor = await_many_executor(&program, await_many_items(), GenerationId::new(7));
    let original = executor
        .program
        .task_source
        .as_ref()
        .expect("genuine Source is retained");
    for index in 0..2 {
        let limits = crate::plan::RuntimeTaskPlanSealLimits::default();
        let admission = crate::value::RuntimeRetainedValueAdmission::for_program(
            original.program_owner(),
            crate::entry::RuntimeSchemaLimits::engine_default(),
        );
        let mut meter = admission.task_source_meter(limits).unwrap();
        let source = original
            .awbc_template_source(
                crate::awbc::schema::AwbcTaskPlanId(index),
                limits,
                &mut meter,
            )
            .unwrap();
        assert_eq!(
            source.task_plan().definition().family(),
            if index == 0 {
                crate::task::NeedProducerFamily::AwaitManyBase
            } else {
                crate::task::NeedProducerFamily::AwaitManyChild
            }
        );
    }
}
#[test]
fn await_many_admission_frontier_survives_product_save_restore_and_rebind() {
    let generation = GenerationId::new(7);
    let program = std::sync::Arc::new(await_many_product_program());
    let mut executor = await_many_executor(&program, await_many_items(), generation);
    let first = executor.step(
        RuntimeStepInput::default(),
        RuntimeStepOptions {
            max_new_task_requests: 1,
            ..RuntimeStepOptions::default()
        },
    );
    assert_eq!(
        first.output.requests.tasks.len(),
        1,
        "{:?}",
        first.output.diagnostics
    );
    let first_task = &first.output.requests.tasks[0];
    let base = match &executor
        .fiber
        .suspension
        .as_ref()
        .expect("fanout suspends")
        .reason
    {
        crate::awbc::fiber::FiberSuspensionReason::AwaitMany(state) => state
            .base
            .as_ref()
            .expect("accepted collector")
            .correlation(),
        _ => panic!("AwaitMany continuation"),
    };
    let live = executor.snapshot_for_save().expect("fanout is saveable");
    let saved = AwbcProductExecutorSaveSnapshot::from_live(&live, executor.admitted_program())
        .expect("inert snapshot");
    let encoded = serde_json::to_string(&saved).expect("snapshot serializes");
    let decoded: AwbcProductExecutorSaveSnapshot =
        serde_json::from_str(&encoded).expect("snapshot decodes");
    let restored_live = decoded
        .into_live_for_program(executor.admitted_program())
        .expect("program-bound restore");
    let mut restored = await_many_executor(&program, await_many_items(), generation);
    restored = restored
        .restore_snapshot_owned(restored_live)
        .expect("accepted receipts restore");
    let next_generation = GenerationId::new(8);
    restored
        .rebind_generation(next_generation)
        .expect("future admissions rebind");
    let resumed = restored.step(
        RuntimeStepInput {
            task_events: vec![
                producer_task_event(
                    generation,
                    first_task.handle().correlation,
                    1,
                    TaskEventKind::Ready(RuntimePayload(RuntimeValue::String("one".into()))),
                )
                .into(),
            ],
            ..RuntimeStepInput::default()
        },
        RuntimeStepOptions {
            max_new_task_requests: 2,
            ..RuntimeStepOptions::default()
        },
    );
    assert_eq!(
        resumed.output.requests.tasks.len(),
        2,
        "{:?}",
        resumed.output.diagnostics
    );
    for task in &resumed.output.requests.tasks {
        assert_eq!(task.handle().correlation.generation, next_generation);
        assert_ne!(task.task_id(), first_task.task_id());
    }
    assert!(
        matches!(&restored.fiber.suspension.as_ref().expect("remaining children").reason,
        crate::awbc::fiber::FiberSuspensionReason::AwaitMany(state)
        if state.base.as_ref().map(|handle| handle.correlation()) == Some(base)
            && state.next_index == 3 && state.in_flight.len() == 2)
    );
    // Rebinding affects future launches. Retained children and the collector
    // keep their exact receipts even when their generations differ.
    restored
        .fiber
        .validate_for_program(&restored.program)
        .unwrap();
    let before = crate::awbc::fiber::AwbcFiberStateSnapshot::from_live(
        &restored.fiber,
        &mut restored
            .program
            .retained_value_admission(crate::entry::RuntimeSchemaLimits::engine_default()),
    )
    .unwrap();
    let rehydrated = restored
        .program
        .restore_fiber_snapshot(before.clone())
        .unwrap();
    assert_eq!(
        crate::awbc::fiber::AwbcFiberStateSnapshot::from_live(
            &rehydrated,
            &mut restored
                .program
                .retained_value_admission(crate::entry::RuntimeSchemaLimits::engine_default())
        )
        .unwrap(),
        before
    );
}

#[test]
fn await_many_checkpoint_requires_the_original_source_lease_and_rejects_changed_operands() {
    use crate::awbc::fiber::{AwbcFiberStateSnapshot, FiberStateError, FiberSuspensionReason};
    let mut executor = await_many_executor(
        &await_many_product_program(),
        await_many_items(),
        GenerationId::new(7),
    );
    let step = executor.step(
        RuntimeStepInput::default(),
        RuntimeStepOptions {
            max_new_task_requests: 1,
            ..RuntimeStepOptions::default()
        },
    );
    assert_eq!(
        step.output.requests.tasks.len(),
        1,
        "{:?}",
        step.output.diagnostics
    );
    let limits = crate::entry::RuntimeSchemaLimits::engine_default();
    let owner = crate::task::RuntimeProgramOwner::Awbc(executor.program_arc());
    assert!(
        executor
            .fiber
            .checkpoint(
                &mut crate::value::RuntimeRetainedValueAdmission::for_program(owner, limits),
            )
            .is_err(),
        "an executable alone cannot authenticate retained template operands"
    );
    let before = AwbcFiberStateSnapshot::from_live(
        &executor.fiber,
        &mut executor.program.retained_value_admission(limits),
    )
    .unwrap();
    let checkpoint = executor
        .fiber
        .checkpoint(&mut executor.program.retained_value_admission(limits))
        .unwrap();
    let foreign = super::AwbcProductProgram::admit(
        executor.program_arc(),
        crate::awbc::verify::AwbcVerifyBudget::default(),
        crate::awbc::verify::AwbcVerifyContext::default(),
        crate::plan::RuntimeTaskSourceArtifactLimits::default(),
        None,
    )
    .unwrap();
    assert!(std::sync::Arc::ptr_eq(
        &foreign.program_arc(),
        &executor.program_arc()
    ));
    assert!(matches!(
        executor.fiber.restore(checkpoint.clone(), &foreign),
        Err(FiberStateError::CheckpointProgramOwner)
    ));
    let mut altered = before.clone();
    let FiberSuspensionReason::AwaitMany(state) = &mut altered.suspension.as_mut().unwrap().reason
    else {
        panic!("AwaitMany suspension");
    };
    state.items[0] =
        crate::value::AwbcRuntimeValueSnapshot::String("changed but well typed".into());
    assert!(executor.program.restore_fiber_snapshot(altered).is_err());
    assert_eq!(
        AwbcFiberStateSnapshot::from_live(
            &executor.fiber,
            &mut executor.program.retained_value_admission(limits),
        )
        .unwrap(),
        before
    );
    executor
        .fiber
        .restore(checkpoint, &executor.program)
        .unwrap();
    assert_eq!(
        AwbcFiberStateSnapshot::from_live(
            &executor.fiber,
            &mut executor.program.retained_value_admission(limits),
        )
        .unwrap(),
        before
    );
}

#[test]
fn await_many_checkpoint_rejects_a_substituted_original_host_operation() {
    use crate::awbc::fiber::{AwbcFiberStateSnapshot, FiberSuspensionReason};

    let mut executor = await_many_executor(
        &await_many_product_program(),
        await_many_items(),
        GenerationId::new(7),
    );
    let step = executor.step(
        RuntimeStepInput::default(),
        RuntimeStepOptions {
            max_new_task_requests: 1,
            ..RuntimeStepOptions::default()
        },
    );
    assert_eq!(step.output.requests.tasks.len(), 1);
    let limits = crate::entry::RuntimeSchemaLimits::engine_default();
    let snapshot = AwbcFiberStateSnapshot::from_live(
        &executor.fiber,
        &mut executor.program.retained_value_admission(limits),
    )
    .unwrap();
    assert!(
        executor
            .program
            .restore_fiber_snapshot(snapshot.clone())
            .is_ok()
    );

    let mut altered = snapshot.clone();
    let FiberSuspensionReason::AwaitMany(state) = &mut altered.suspension.as_mut().unwrap().reason
    else {
        panic!("AwaitMany suspension")
    };
    let handle = state.base.as_mut().unwrap();
    let original_correlation = handle.correlation();
    let mut image = serde_json::to_value(&*handle).unwrap();
    let operation = &mut image["spec"]["request"]["Host"]["Custom"]["operation"];
    assert_eq!(*operation, "read");
    *operation = "substituted".into();
    *handle = serde_json::from_value(image).unwrap();
    assert_eq!(handle.correlation(), original_correlation);

    assert!(executor.program.restore_fiber_snapshot(altered).is_err());
    assert_eq!(
        AwbcFiberStateSnapshot::from_live(
            &executor.fiber,
            &mut executor.program.retained_value_admission(limits),
        )
        .unwrap(),
        snapshot,
    );
}

#[test]
fn await_many_product_restore_rejects_a_substituted_host_argument() {
    use crate::awbc::fiber::FiberSuspensionReason;
    use crate::value::AwbcRuntimeValueSnapshot;

    let generation = GenerationId::new(7);
    let program = await_many_product_program();
    let mut running = await_many_executor(&program, await_many_items(), generation);
    let step = running.step(
        RuntimeStepInput::default(),
        RuntimeStepOptions {
            max_new_task_requests: 1,
            ..RuntimeStepOptions::default()
        },
    );
    assert_eq!(step.output.requests.tasks.len(), 1);
    let correlation = step.output.requests.tasks[0].handle().correlation;
    let saved = AwbcProductExecutorSaveSnapshot::from_live(
        &running.snapshot_for_save().unwrap(),
        running.admitted_program(),
    )
    .unwrap();
    let change_argument = |image: &mut serde_json::Value| {
        let value = &mut image["spec"]["request"]["Host"]["Custom"]["args"][0];
        assert_eq!(
            *value,
            serde_json::to_value(AwbcRuntimeValueSnapshot::String("one".into())).unwrap()
        );
        *value = serde_json::to_value(AwbcRuntimeValueSnapshot::String("altered".into())).unwrap();
    };

    let mut accepted_mutations = Vec::new();
    for (change_fiber, change_journal) in
        [(false, false), (true, false), (false, true), (true, true)]
    {
        let mut image = saved.clone();
        if change_fiber {
            let FiberSuspensionReason::AwaitMany(state) =
                &mut image.fiber.suspension.as_mut().unwrap().reason
            else {
                panic!("expected a suspended AwaitMany")
            };
            let handle = &mut state.in_flight[0].handle;
            assert_eq!(handle.correlation(), correlation);
            let mut wire = serde_json::to_value(&*handle).unwrap();
            change_argument(&mut wire);
            *handle = serde_json::from_value(wire).unwrap();
            assert_eq!(handle.correlation(), correlation);
        }
        if change_journal {
            let row = image
                .need_producers
                .task_admissions
                .iter_mut()
                .find(|row| row.handle().correlation == correlation)
                .unwrap();
            let mut wire = serde_json::to_value(&*row).unwrap();
            change_argument(&mut wire);
            *row = serde_json::from_value(wire).unwrap();
            assert_eq!(row.handle().correlation, correlation);
        }
        let cold = await_many_executor(&program, await_many_items(), generation);
        let before = cold.snapshot().unwrap();
        let result = match image.into_live_for_program(cold.admitted_program()) {
            Ok(image) => cold.restore_snapshot_owned(image),
            Err(error) => Err((cold, error)),
        };
        match result {
            Ok(_) if change_fiber || change_journal => {
                accepted_mutations.push((change_fiber, change_journal));
            }
            Ok(_) => {}
            Err((original, error)) => {
                assert!(change_fiber || change_journal, "unmodified save: {error}");
                assert_eq!(original.snapshot().unwrap(), before);
            }
        }
    }
    assert!(
        accepted_mutations.is_empty(),
        "accepted (fiber, journal) mutations: {accepted_mutations:?}"
    );
}

#[test]
fn await_many_partial_fanout_survives_restore_when_task_quota_is_exhausted() {
    let generation = GenerationId::new(7);
    let program = await_many_product_program();
    let items = await_many_items();
    let mut executor = await_many_executor(&program, items.clone(), generation);
    let first = executor.step(
        RuntimeStepInput::default(),
        RuntimeStepOptions {
            max_new_task_requests: 1,
            ..RuntimeStepOptions::default()
        },
    );
    assert_eq!(
        first.output.requests.tasks.len(),
        1,
        "stop={:?}, status={:?}, diagnostics={:?}, suspension={:?}",
        first.stop_reason,
        first.fiber_status,
        first.output.diagnostics,
        executor.fiber.suspension
    );
    assert!(first.output.diagnostics.is_empty());
    assert_ne!(first.stop_reason, RuntimeStepStopReason::Failed);
    let first_task = first.output.requests.tasks[0].clone();
    let invocation = match executor
        .fiber
        .suspension
        .as_ref()
        .map(|suspension| &suspension.reason)
    {
        Some(crate::awbc::fiber::FiberSuspensionReason::AwaitMany(state)) => {
            assert_eq!(state.next_index, 1);
            assert_eq!(state.in_flight.len(), 1);
            assert_eq!(
                state.in_flight[0].handle.correlation().task_id,
                first_task.task_id()
            );
            state
                .base
                .as_ref()
                .expect("accepted AwaitMany collector")
                .correlation()
        }
        _ => panic!("quota leaves the fan-out safely suspended"),
    };

    let live = executor
        .snapshot_for_save()
        .expect("partial AwaitMany continuation is saveable");
    let saved = AwbcProductExecutorSaveSnapshot::from_live(&live, executor.admitted_program())
        .expect("partial AwaitMany Product state serializes");
    let encoded = serde_json::to_string(&saved).expect("Product save serializes");
    let decoded: AwbcProductExecutorSaveSnapshot =
        serde_json::from_str(&encoded).expect("Product save decodes");
    let restored_live = decoded
        .into_live_for_program(executor.admitted_program())
        .expect("partial AwaitMany continuation restores");
    let mut restored = await_many_executor(&program, items, generation);
    restored = restored
        .restore_snapshot_owned(restored_live)
        .expect("partial AwaitMany identity and links validate");

    let ready = producer_task_event(
        generation,
        first_task.handle().correlation,
        1,
        TaskEventKind::Ready(RuntimePayload(RuntimeValue::String("one".to_owned()))),
    );
    let resumed = restored.step(
        RuntimeStepInput {
            task_events: vec![ready.into()],
            ..RuntimeStepInput::default()
        },
        RuntimeStepOptions {
            max_new_task_requests: 2,
            ..RuntimeStepOptions::default()
        },
    );
    assert_eq!(resumed.output.requests.tasks.len(), 2);
    assert!(
        resumed.output.diagnostics.is_empty(),
        "{:?}",
        resumed.output
    );
    let [delivery] = resumed.output.task_deliveries.as_slice() else {
        panic!("the first dispatch must be delivered once")
    };
    assert_eq!(delivery.task_id, first_task.task_id());
    assert_eq!(delivery.cursor.sequence.0, 1);
    assert_ne!(resumed.stop_reason, RuntimeStepStopReason::Failed);
    assert!(
        resumed
            .output
            .requests
            .tasks
            .iter()
            .all(|task| task.task_id() != first_task.task_id())
    );
    assert_ne!(
        resumed.output.requests.tasks[0].task_id(),
        resumed.output.requests.tasks[1].task_id()
    );
    assert!(matches!(
        restored
            .fiber
            .suspension
            .as_ref()
            .map(|suspension| &suspension.reason),
        Some(crate::awbc::fiber::FiberSuspensionReason::AwaitMany(state))
            if state.base.as_ref().map(|handle| handle.correlation()) == Some(invocation)
                && state.next_index == 3
                && state.in_flight.len() == 2
    ));
}

#[test]
fn await_many_inert_input_and_site_failures_precede_construction_and_preserve_fiber() {
    use crate::awbc::fiber::{AwbcFiberStateSnapshot, FiberResumeTarget, FiberSuspensionReason};
    use crate::value::{AwbcRuntimeValueSnapshot, AwbcRuntimeValueSnapshotError};
    let program = await_many_product_program();
    let mut executor = await_many_executor(&program, await_many_items(), GenerationId::new(7));
    executor.step(
        RuntimeStepInput::default(),
        RuntimeStepOptions {
            max_new_task_requests: 1,
            ..RuntimeStepOptions::default()
        },
    );
    let owner = crate::task::RuntimeProgramOwner::Awbc(executor.program_arc());
    let before = AwbcFiberStateSnapshot::from_live(
        &executor.fiber,
        &mut executor
            .program
            .retained_value_admission(crate::entry::RuntimeSchemaLimits::engine_default()),
    )
    .unwrap();
    for case in 0..4 {
        let mut forged = before.clone();
        let suspension = forged.suspension.as_mut().unwrap();
        let FiberSuspensionReason::AwaitMany(state) = &mut suspension.reason else {
            panic!("AwaitMany suspension");
        };
        match case {
            0 => {
                state.items[0] =
                    AwbcRuntimeValueSnapshot::Callable(crate::value::AwbcRuntimeCallableSnapshot {
                        state: crate::runtime_id::RuntimeCallableStateId::from_zero_based(0)
                            .unwrap(),
                        retained_order: crate::value::RuntimeInputOrder::canonical(0),
                        retained: vec![],
                    });
            }
            1 => state.next_index = 0,
            2 => state.plan = crate::awbc::schema::AwbcTaskPlanId(1),
            _ => suspension.resume = FiberResumeTarget::Exact(forged.cursor),
        }
        let error = executor
            .program
            .restore_fiber_snapshot(forged.clone())
            .unwrap_err();
        if case == 0 {
            assert!(matches!(
                error,
                AwbcRuntimeValueSnapshotError::ProgramType(_)
            ));
        }
        assert!(
            executor
                .fiber
                .replace_from_snapshot(forged, &owner)
                .is_err()
        );
        assert_eq!(
            AwbcFiberStateSnapshot::from_live(
                &executor.fiber,
                &mut executor
                    .program
                    .retained_value_admission(crate::entry::RuntimeSchemaLimits::engine_default())
            )
            .unwrap(),
            before
        );
    }
}

#[test]
fn ensure_content_instruction_projects_typed_content_request() {
    let mut executor =
        AwbcProductStepExecutor::for_entry(content_ensure_program(), AwbcEntryId(0), 64)
            .expect("content product executor starts");

    let first = executor.step(RuntimeStepInput::default(), RuntimeStepOptions::default());

    assert_eq!(first.output.requests.ensure_content.len(), 1);
    assert_eq!(
        first.output.requests.ensure_content[0].content,
        "line.content"
    );
    assert!(first.output.requests.ensure_content[0].resources.is_empty());
    assert_eq!(first.stats.executed_ops, 1);

    let second = executor.step(RuntimeStepInput::default(), RuntimeStepOptions::default());

    assert!(second.output.requests.ensure_content.is_empty());
    assert_eq!(second.stop_reason, RuntimeStepStopReason::Done);
}

#[test]
fn trap_terminators_project_typed_runtime_diagnostics() {
    let cases = [
        (AwbcTrapCode::TypeMismatch, RuntimeDiagnosticCategory::Type),
        (
            AwbcTrapCode::PatternMismatch,
            RuntimeDiagnosticCategory::Pattern,
        ),
        (
            AwbcTrapCode::HostAbiMismatch,
            RuntimeDiagnosticCategory::Host,
        ),
        (
            AwbcTrapCode::CapabilityDenied,
            RuntimeDiagnosticCategory::Capability,
        ),
        (
            AwbcTrapCode::DivisionByZero,
            RuntimeDiagnosticCategory::Runtime,
        ),
        (
            AwbcTrapCode::InvalidIndex,
            RuntimeDiagnosticCategory::Runtime,
        ),
        (
            AwbcTrapCode::MissingDynamicTarget,
            RuntimeDiagnosticCategory::Runtime,
        ),
        (
            AwbcTrapCode::ExplicitPanic,
            RuntimeDiagnosticCategory::Runtime,
        ),
        (
            AwbcTrapCode::UninitializedRegister,
            RuntimeDiagnosticCategory::Runtime,
        ),
        (
            AwbcTrapCode::InternalInvariant,
            RuntimeDiagnosticCategory::Internal,
        ),
        (
            AwbcTrapCode::MissingRegistryValue,
            RuntimeDiagnosticCategory::Runtime,
        ),
        (
            AwbcTrapCode::RetainedSessionLimit,
            RuntimeDiagnosticCategory::Budget,
        ),
        (
            AwbcTrapCode::FunctionFallthrough,
            RuntimeDiagnosticCategory::Internal,
        ),
        (AwbcTrapCode::ArgumentCount, RuntimeDiagnosticCategory::Type),
        (
            AwbcTrapCode::InvalidFanoutLimit,
            RuntimeDiagnosticCategory::Type,
        ),
        (
            AwbcTrapCode::CopyOfAffineValue,
            RuntimeDiagnosticCategory::Type,
        ),
        (
            AwbcTrapCode::NoSelectableOption,
            RuntimeDiagnosticCategory::Type,
        ),
        (
            AwbcTrapCode::IntegerSumOutOfRange,
            RuntimeDiagnosticCategory::Runtime,
        ),
        (
            AwbcTrapCode::FiberIdentityOverflow,
            RuntimeDiagnosticCategory::Budget,
        ),
    ];
    assert_eq!(
        cases
            .map(|(code, _)| code)
            .into_iter()
            .collect::<std::collections::BTreeSet<_>>(),
        AwbcTrapCode::ALL.iter().copied().collect(),
    );

    for (code, category) in cases {
        let message = "authored failure";
        let mut executor =
            AwbcProductStepExecutor::for_entry(trap_program(code, message), AwbcEntryId(0), 64)
                .expect("trap product executor starts");

        let result = executor.step(RuntimeStepInput::default(), RuntimeStepOptions::default());

        assert_eq!(result.stop_reason, RuntimeStepStopReason::Failed);
        assert_eq!(result.stats.diagnostics, 1);
        assert_eq!(result.output.diagnostics.len(), 1);
        let diagnostic = &result.output.diagnostics[0];
        assert_eq!(diagnostic.trap_code(), Some(code));
        let wire = serde_json::to_value(diagnostic).unwrap();
        assert_eq!(wire["reason"]["trap"], code.as_str());
        assert_eq!(
            serde_json::from_value::<crate::step::RuntimeDiagnostic>(wire).unwrap(),
            *diagnostic
        );
        assert_eq!(diagnostic.category, category);
        assert_eq!(diagnostic.message, message);
        assert_eq!(
            result.fiber_status,
            FlowFiberStatus::Failed(diagnostic.clone())
        );
    }
}

#[test]
fn effect_mapping_table_covers_every_awbc_effect_kind() {
    let mut program = AwbcProgram::default();
    let cases = [
        (AwbcEffectKind::Wait, true),
        (AwbcEffectKind::Audio, false),
        (AwbcEffectKind::Call, true),
        (AwbcEffectKind::Log, true),
        (AwbcEffectKind::SignalWrite, true),
        (AwbcEffectKind::MetricWrite, true),
        (AwbcEffectKind::EmitEvent, true),
        (AwbcEffectKind::Out, true),
        (AwbcEffectKind::Return, true),
        (AwbcEffectKind::Panic, true),
        (AwbcEffectKind::Fail, true),
        (AwbcEffectKind::Bail, true),
        (AwbcEffectKind::Ensure, true),
        (AwbcEffectKind::Assert, true),
        (AwbcEffectKind::Close, true),
        (AwbcEffectKind::Select, true),
        (AwbcEffectKind::Break, true),
        (AwbcEffectKind::Continue, true),
        (AwbcEffectKind::RegistryWrite, false),
        (AwbcEffectKind::EmitAction, false),
        (AwbcEffectKind::RegistryDrop, false),
    ];

    assert_eq!(cases.map(|(kind, _)| kind).as_slice(), AwbcEffectKind::ALL);

    for (kind, should_map_to_line_effect) in cases {
        let effect = push_effect_plan(&mut program, kind);
        let mapped = program.map_product_effect(effect, &[]);
        assert_eq!(
            matches!(mapped, MappedEffect::Line(_)),
            should_map_to_line_effect
        );
        assert_eq!(
            matches!(mapped, MappedEffect::Unsupported(_)),
            !should_map_to_line_effect
        );
    }
}

#[test]
fn wait_effect_mapping_accepts_only_a_typed_duration_target() {
    let mut program = AwbcProgram::default();
    let effect = push_effect_plan(&mut program, AwbcEffectKind::Wait);

    let mapped = program.map_product_effect(effect, &[]);
    assert!(matches!(
        mapped,
        MappedEffect::Line(LineEffectRequest::Wait(
            crate::effect::RuntimeWaitTarget::Duration(duration)
        )) if duration.as_nanos() == 5
    ));

    let non_duration = constant_string(&mut program, ".checkpoint");
    program.effect_plans[effect.index()].payload = crate::awbc::schema::AwbcEffectPayload::Wait(
        crate::awbc::schema::AwbcWaitDuration::Constant(non_duration),
    );
    let mapped = program.map_product_effect(effect, &[]);
    let MappedEffect::Unsupported(diagnostic) = mapped else {
        panic!("a non-Duration wait target must not become a runtime wait request");
    };
    assert_eq!(diagnostic.category, RuntimeDiagnosticCategory::Type);

    program.effect_plans[effect.index()].payload =
        crate::awbc::schema::AwbcEffectPayload::Wait(crate::awbc::schema::AwbcWaitDuration::Input);
    let mapped = program.map_product_effect(effect, &[]);
    let MappedEffect::Unsupported(diagnostic) = mapped else {
        panic!("a missing wait target must not become an empty runtime expression");
    };
    assert_eq!(diagnostic.category, RuntimeDiagnosticCategory::Internal);

    assert!(matches!(program.map_product_effect(effect,
        &[RuntimeValue::Duration(crate::time::LogicalDuration::from_nanos(350_000_000))]),
        MappedEffect::Line(LineEffectRequest::Wait(crate::effect::RuntimeWaitTarget::Duration(duration)))
        if duration.as_nanos() == 350_000_000));
    assert!(
        matches!(program.map_product_effect(effect, &[RuntimeValue::Bool(true)]),
        MappedEffect::Unsupported(diagnostic) if diagnostic.category == RuntimeDiagnosticCategory::Type)
    );
    assert!(
        matches!(program.map_product_effect(effect, &[RuntimeValue::Unit, RuntimeValue::Unit]),
        MappedEffect::Unsupported(diagnostic) if diagnostic.category == RuntimeDiagnosticCategory::Internal)
    );
}

#[test]
fn assertion_effect_mapping_retains_typed_guard_and_payload() {
    let mut program = AwbcProgram::default();
    let effect = push_effect_plan(&mut program, AwbcEffectKind::Assert);
    let message = constant_string(&mut program, "must be ready");
    effect_test_arguments_mut(&mut program, effect)[2] = message;

    let mapped = program.map_product_effect(effect, &[RuntimeValue::Bool(false)]);
    let MappedEffect::Line(LineEffectRequest::Assert(assertion)) = mapped else {
        panic!("well-formed assertion effect must map to typed core assertion data");
    };
    assert_eq!(
        assertion.guard(),
        RuntimeAssertionGuardId::try_from_bytes([7; 16]).expect("fixture guard")
    );
    assert_eq!(assertion.condition(), "false");
    assert_eq!(assertion.message(), "must be ready");
    assert_eq!(assertion.profile(), RuntimeAssertionProfile::Always);
}

#[test]
fn pre_materialized_assertion_effect_retains_its_condition_label() {
    let mut program = AwbcProgram::default();
    let effect = push_effect_plan(&mut program, AwbcEffectKind::Assert);
    let condition = constant_string(&mut program, "debug_flag");
    effect_test_arguments_mut(&mut program, effect)[1] = condition;

    let mapped = program.map_product_effect(effect, &[]);
    let MappedEffect::Line(LineEffectRequest::Assert(assertion)) = mapped else {
        panic!("pre-materialized assertion request must remain a typed line effect");
    };
    assert_eq!(assertion.condition(), "debug_flag");
    assert_eq!(assertion.message(), "arg2");
}

#[test]
fn assertion_effect_mapping_omits_true_condition() {
    let mut program = AwbcProgram::default();
    let effect = push_effect_plan(&mut program, AwbcEffectKind::Assert);

    let mapped = program.map_product_effect(
        effect,
        &[
            RuntimeValue::Bool(true),
            RuntimeValue::String("must be ready".to_owned()),
        ],
    );

    assert!(matches!(mapped, MappedEffect::Omitted));
}

#[test]
fn assertion_effect_mapping_rejects_non_bool_condition() {
    let mut program = AwbcProgram::default();
    let effect = push_effect_plan(&mut program, AwbcEffectKind::Assert);

    let mapped = program.map_product_effect(
        effect,
        &[
            RuntimeValue::String("false".to_owned()),
            RuntimeValue::String("must be ready".to_owned()),
        ],
    );

    let MappedEffect::Unsupported(diagnostic) = mapped else {
        panic!("non-Bool assertion conditions must be rejected before label materialization");
    };
    assert_eq!(diagnostic.category, RuntimeDiagnosticCategory::Type);
}

#[test]
fn assertion_effect_mapping_rejects_unknown_profile_without_fallback() {
    let mut program = AwbcProgram::default();
    let effect = push_effect_plan(&mut program, AwbcEffectKind::Assert);
    assert!(matches!(
        program.map_product_effect(effect, &[]),
        MappedEffect::Line(LineEffectRequest::Assert(_))
    ));
    let invalid_profile = constant_string(&mut program, "unknown_profile");
    effect_test_arguments_mut(&mut program, effect)[3] = invalid_profile;

    let mapped = program.map_product_effect(effect, &[]);

    let MappedEffect::Unsupported(diagnostic) = mapped else {
        panic!("unknown assertion profiles must not fall back to the always profile");
    };
    assert_eq!(diagnostic.category, RuntimeDiagnosticCategory::Internal);
}

#[test]
fn audio_effect_mapping_unknown_command_reference_is_typed_internal_diagnostic() {
    let mut program = AwbcProgram::default();
    let effect = push_effect_plan(&mut program, AwbcEffectKind::Audio);

    let mapped = program.map_product_effect(effect, &[]);

    let MappedEffect::Unsupported(diagnostic) = mapped else {
        panic!("malformed audio payload must not map to a line or audio request");
    };
    assert_eq!(diagnostic.category, RuntimeDiagnosticCategory::Internal);
}

#[test]
fn audio_effect_mapping_missing_arg_is_typed_internal_diagnostic() {
    let mut program = AwbcProgram::default();
    program.audio_commands.push(AwbcAudioCommand::StopAll {
        fade_out_millis: AwbcAudioValueRef::Arg(AwbcAudioArg::new(0)),
    });
    let effect = push_effect_plan(&mut program, AwbcEffectKind::Audio);
    program.effect_plans[effect.index()].payload =
        crate::awbc::schema::AwbcEffectPayload::Audio(AwbcAudioCommandId(0));

    let mapped = program.map_product_effect(effect, &[]);

    let MappedEffect::Unsupported(diagnostic) = mapped else {
        panic!("missing audio dynamic arg must not map to a request");
    };
    assert_eq!(diagnostic.category, RuntimeDiagnosticCategory::Internal);
}

#[test]
fn audio_effect_mapping_invalid_identifier_is_typed_type_diagnostic() {
    let mut program = AwbcProgram::default();
    let invalid_voice = constant_string(&mut program, "   ");
    program.audio_commands.push(AwbcAudioCommand::Stop {
        voice: AwbcAudioValueRef::Const(invalid_voice),
        fade_out_millis: AwbcAudioValueRef::Arg(AwbcAudioArg::new(0)),
    });
    let effect = push_effect_plan(&mut program, AwbcEffectKind::Audio);
    program.effect_plans[effect.index()].payload =
        crate::awbc::schema::AwbcEffectPayload::Audio(AwbcAudioCommandId(0));

    let mapped = program.map_product_effect(effect, &[RuntimeValue::u32(25)]);

    let MappedEffect::Unsupported(diagnostic) = mapped else {
        panic!("invalid audio identifier must not map to a request");
    };
    assert_eq!(diagnostic.category, RuntimeDiagnosticCategory::Type);
}

fn trap_program(code: AwbcTrapCode, message: &str) -> AwbcProgram {
    let mut program = return_program();
    let id = AwbcStringId(u32::try_from(program.strings.len()).unwrap());
    program.strings.push(message.to_owned());
    program.blocks[0].terminator = AwbcTerminator::Trap {
        code,
        message: Some(id),
    };
    program.canonicalize_string_table();
    program
}

fn return_program() -> AwbcProgram {
    let strings = vec!["entry.main".to_owned()];
    let signature = AwbcSignature {
        params: Vec::new(),
        result: None,
        effects: AwbcEffectSetId(0),
    };
    AwbcProgram {
        strings,
        signatures: vec![signature],
        frame_layouts: vec![AwbcFrameLayout {
            scopes: Vec::new(),
            slots: Vec::new(),
            max_scope_depth: 0,
        }],
        blocks: vec![AwbcBlock {
            owner: AwbcFunctionId(0),
            instructions: AwbcTableRange::new(0, 0),
            terminator: AwbcTerminator::Return { value: None },
            safe_point: AwbcSafePointKind::FlowEntry,
            source_map: None,
        }],
        functions: vec![AwbcFunction {
            definition: crate::plan::RuntimeFunctionDefinitionIdentity::from_accepted_identity(*blake3::hash(b"crates.arcweft-core.src.awbc.product_step.tests.return_program.definition.0.v1\0").as_bytes()),
            semantic_role: crate::plan::RuntimeFunctionSemanticRole::Ordinary,
            public_id: Some(AwbcStringId(0)),
            kind: AwbcFunctionKind::Flow,
            signature: AwbcSignatureId(0),
            type_context: None,
            input_ownership: Vec::new(),
            frame_layout: AwbcFrameLayoutId(0),
            blocks: AwbcTableRange::new(0, 1),
            entry_block: AwbcBlockId(0),
            flags: AwbcFunctionFlags::default(),
        }],
        flow_bindings: vec![test_flow_binding()],
        flow_executables: vec![test_flow_executable()],
        entries: vec![crate::awbc::schema::AwbcEntry {
            runtime_id: crate::plan::EntryRuntimeId::canonical("main")
                .expect("test entry runtime ID is valid"),
            binding: crate::entry::EntryBindingIdentity::from_bytes([1; 32]),
            public_id: AwbcStringId(0),
            kind: crate::awbc::schema::AwbcEntryKind::Cli,
            target: crate::awbc::schema::AwbcEntryTarget::Function {
                function: AwbcFunctionId(0),
            },
            roles: crate::entry::RuntimeEntryRoles::None,
        }],
        ..AwbcProgram::default()
    }
}

fn content_ensure_program() -> AwbcProgram {
    let strings = vec!["entry.main".to_owned(), "line.content".to_owned()];
    let signature = AwbcSignature {
        params: Vec::new(),
        result: None,
        effects: AwbcEffectSetId(0),
    };
    AwbcProgram {
        strings,
        signatures: vec![signature],
        frame_layouts: vec![AwbcFrameLayout {
            scopes: Vec::new(),
            slots: Vec::new(),
            max_scope_depth: 0,
        }],
        content_templates: vec![AwbcDialogueContentTemplate {
            id: crate::runtime_id::RuntimeDialogueContentTemplateId::from_zero_based(0)
                .expect("template identity"),
            digest: crate::entry::RuntimeDialogueContentTemplateDigest::ZERO,
            slots: Vec::new(),
            effects: Vec::new(),
        }],
        content_units: vec![AwbcContentUnit {
            public_id: AwbcStringId(1),
            template: crate::runtime_id::RuntimeDialogueContentTemplateId::from_zero_based(0)
                .expect("template identity"),
            marks: Vec::new(),
            effect_site_count: 0,
            line_task_group: None,
            display: None,
            source: None,
            resources: Vec::new(),
        }],
        instructions: vec![AwbcInstruction::EnsureContent {
            content: crate::awbc::schema::AwbcContentUnitId(0),
        }],
        blocks: vec![AwbcBlock {
            owner: AwbcFunctionId(0),
            instructions: AwbcTableRange::new(0, 1),
            terminator: AwbcTerminator::Return { value: None },
            safe_point: AwbcSafePointKind::FlowEntry,
            source_map: None,
        }],
        functions: vec![AwbcFunction {
            definition: crate::plan::RuntimeFunctionDefinitionIdentity::from_accepted_identity(*blake3::hash(b"crates.arcweft-core.src.awbc.product_step.tests.content_ensure_program.definition.0.v1\0").as_bytes()),
            semantic_role: crate::plan::RuntimeFunctionSemanticRole::Ordinary,
            public_id: Some(AwbcStringId(0)),
            kind: AwbcFunctionKind::Flow,
            signature: AwbcSignatureId(0),
            type_context: None,
            input_ownership: Vec::new(),
            frame_layout: AwbcFrameLayoutId(0),
            blocks: AwbcTableRange::new(0, 1),
            entry_block: AwbcBlockId(0),
            flags: AwbcFunctionFlags::default(),
        }],
        flow_bindings: vec![test_flow_binding()],
        flow_executables: vec![test_flow_executable()],
        entries: vec![crate::awbc::schema::AwbcEntry {
            runtime_id: crate::plan::EntryRuntimeId::canonical("main")
                .expect("test entry runtime ID is valid"),
            binding: crate::entry::EntryBindingIdentity::from_bytes([1; 32]),
            public_id: AwbcStringId(0),
            kind: crate::awbc::schema::AwbcEntryKind::Cli,
            target: crate::awbc::schema::AwbcEntryTarget::Function {
                function: AwbcFunctionId(0),
            },
            roles: crate::entry::RuntimeEntryRoles::None,
        }],
        ..AwbcProgram::default()
    }
}

fn host_call_program() -> AwbcProgram {
    let strings = vec![
        "entry.main".to_owned(),
        "host.probe".to_owned(),
        "probe".to_owned(),
        "read".to_owned(),
    ];
    let signature = AwbcSignature {
        params: Vec::new(),
        result: Some(AwbcTypeId(1)),
        effects: AwbcEffectSetId(0),
    };
    let frame_layout = AwbcFrameLayout {
        scopes: Vec::new(),
        slots: vec![AwbcFrameSlot {
            name: None,
            ty: AwbcTypeId(1),
            role: AwbcFrameSlotRole::ReturnValue,
            scope_depth: 0,
        }],
        max_scope_depth: 0,
    };
    AwbcProgram {
        strings,
        runtime_types: vec![
            AwbcRuntimeType::unit(),
            AwbcRuntimeType::new(
                crate::pattern::RuntimeCheckedType::String.semantic_identity_digest(),
                AwbcRuntimeTypeShape::String,
            ),
        ],
        signatures: vec![signature],
        frame_layouts: vec![frame_layout],
        host_calls: vec![AwbcHostCall {
            producer: crate::tests::host_producer(),
            public_id: AwbcStringId(1),
            capability: AwbcStringId(2),
            operation: AwbcStringId(3),
            contract: None,
            signature: AwbcSignatureId(0),
            mode: AwbcHostCallMode::Suspend,
            deterministic: true,
            arguments: Vec::new(),
        }],
        resume_points: vec![AwbcResumePoint {
            function: AwbcFunctionId(0),
            block: AwbcBlockId(1),
            frame_layout: AwbcFrameLayoutId(0),
            kind: AwbcSafePointKind::HostCall,
        }],
        blocks: vec![
            AwbcBlock {
                owner: AwbcFunctionId(0),
                instructions: AwbcTableRange::new(0, 0),
                terminator: AwbcTerminator::HostCall {
                    call: AwbcHostCallId(0),
                    args: Vec::new(),
                    dst: Some(AwbcRegisterId(0)),
                    resume: AwbcResumePointId(0),
                },
                safe_point: AwbcSafePointKind::FlowEntry,
                source_map: None,
            },
            AwbcBlock {
                owner: AwbcFunctionId(0),
                instructions: AwbcTableRange::new(0, 0),
                terminator: AwbcTerminator::Return {
                    value: Some(AwbcRegisterId(0)),
                },
                safe_point: AwbcSafePointKind::Return,
                source_map: None,
            },
        ],
        functions: vec![AwbcFunction {
            definition: crate::plan::RuntimeFunctionDefinitionIdentity::from_accepted_identity(*blake3::hash(b"crates.arcweft-core.src.awbc.product_step.tests.host_call_program.definition.0.v1\0").as_bytes()),
            semantic_role: crate::plan::RuntimeFunctionSemanticRole::Ordinary,
            public_id: Some(AwbcStringId(0)),
            kind: AwbcFunctionKind::Flow,
            signature: AwbcSignatureId(0),
            type_context: None,
            input_ownership: Vec::new(),
            frame_layout: AwbcFrameLayoutId(0),
            blocks: AwbcTableRange::new(0, 2),
            entry_block: AwbcBlockId(0),
            flags: AwbcFunctionFlags::empty().with(AwbcFunctionFlag::MaySuspend),
        }],
        flow_bindings: vec![test_flow_binding()],
        flow_executables: vec![test_flow_executable()],
        entries: vec![crate::awbc::schema::AwbcEntry {
            runtime_id: crate::plan::EntryRuntimeId::canonical("main")
                .expect("test entry runtime ID is valid"),
            binding: crate::entry::EntryBindingIdentity::from_bytes([1; 32]),
            public_id: AwbcStringId(0),
            kind: crate::awbc::schema::AwbcEntryKind::Cli,
            target: crate::awbc::schema::AwbcEntryTarget::Function {
                function: AwbcFunctionId(0),
            },
            roles: crate::entry::RuntimeEntryRoles::None,
        }],
        ..AwbcProgram::default()
    }
}

fn direct_need_handle(program: &AwbcProgram) -> crate::task::RuntimeNeedHandle {
    let AwbcRuntimeTypeShape::Need(item) = program.runtime_types[0].shape() else {
        panic!("fixture Need type")
    };
    crate::tests::reusable_need_with_outcome(
        "need.profile",
        crate::task::TaskOutcomeContract::program(
            program.runtime_types[item.index()].semantic_identity(),
        ),
    )
}

fn direct_need_executor_and_input(
    mut need_states: Vec<RuntimeNeedState>,
) -> (AwbcProductStepExecutor, RuntimeStepInput) {
    let program = direct_need_program();
    let handle = direct_need_handle(&program);
    for state in &mut need_states {
        state.correlation = handle.correlation();
    }
    let mut executor = AwbcProductStepExecutor::for_function_invocation(
        program,
        AwbcEntryId(0),
        AwbcFunctionId(0),
        [RuntimeFlowParameterBinding {
            parameter: crate::entry::FlowParameterCoordinate::from_position(0),
            value: RuntimeValue::NeedHandle(handle.clone()),
        }],
        64,
    )
    .expect("direct Need product executor starts");
    executor
        .need_producers
        .ensure_task(handle.spec().clone())
        .unwrap();
    let input = RuntimeStepInput {
        need_states,
        ..RuntimeStepInput::default()
    };
    (executor, input)
}

fn typed_direct_need_executor_and_input(
    mut need_states: Vec<RuntimeNeedState>,
) -> (AwbcProductStepExecutor, RuntimeStepInput) {
    let program = typed_direct_need_program();
    let handle = direct_need_handle(&program);
    for state in &mut need_states {
        state.correlation = handle.correlation();
    }
    let mut executor = AwbcProductStepExecutor::for_function_invocation(
        program,
        AwbcEntryId(0),
        AwbcFunctionId(0),
        [RuntimeFlowParameterBinding {
            parameter: crate::entry::FlowParameterCoordinate::from_position(0),
            value: RuntimeValue::NeedHandle(handle.clone()),
        }],
        64,
    )
    .expect("typed Need product executor starts");
    executor
        .need_producers
        .ensure_task(handle.spec().clone())
        .unwrap();
    let input = RuntimeStepInput {
        need_states,
        ..RuntimeStepInput::default()
    };
    (executor, input)
}

fn direct_need_step_options() -> RuntimeStepOptions {
    RuntimeStepOptions {
        mode: crate::step::RuntimeStepMode::Drain,
        budget: crate::step::RuntimeStepBudget { max_ops: 64 },
        max_new_task_requests: usize::MAX,
    }
}

fn runtime_need_state(sequence: u64, state: Need<RuntimePayload>) -> RuntimeNeedState {
    let state = match state {
        Need::NotStarted => Need::NotStarted,
        Need::Pending(progress) => Need::Pending(progress),
        Need::Ready(value) => Need::Ready(crate::task::RuntimeNeedOutcome::Value(value)),
        Need::Cancelled => Need::Cancelled,
    };
    let cursor =
        (!matches!(state, Need::NotStarted)).then_some(crate::task::TaskPublicationCursor {
            logical_epoch: LogicalEpoch(7),
            sequence: TaskSequence(sequence),
        });
    RuntimeNeedState::new(
        direct_need_handle(&direct_need_program()).correlation(),
        cursor,
        state,
    )
}

fn direct_need_program() -> AwbcProgram {
    let need_ty = AwbcTypeId(0);
    let dynamic_ty = AwbcTypeId(1);
    AwbcProgram {
        strings: vec!["entry.main".to_owned(), "need".to_owned()],
        runtime_types: vec![
            AwbcRuntimeType::new(
                RuntimeSemanticTypeId::from_bytes([91; 32]),
                AwbcRuntimeTypeShape::Need(AwbcTypeId(1)),
            ),
            AwbcRuntimeType::dynamic(),
        ],
        signatures: vec![AwbcSignature {
            params: vec![need_ty],
            result: Some(dynamic_ty),
            effects: AwbcEffectSetId(0),
        }],
        frame_layouts: vec![AwbcFrameLayout {
            scopes: Vec::new(),
            slots: vec![
                AwbcFrameSlot {
                    name: Some(AwbcStringId(1)),
                    ty: need_ty,
                    role: AwbcFrameSlotRole::Parameter,
                    scope_depth: 0,
                },
                AwbcFrameSlot {
                    name: None,
                    ty: dynamic_ty,
                    role: AwbcFrameSlotRole::ReturnValue,
                    scope_depth: 0,
                },
            ],
            max_scope_depth: 0,
        }],
        patterns: vec![AwbcPattern::Bind {
            target: AwbcRegisterId(1),
            mutable: false,
            expected: Some(dynamic_ty),
        }],
        resume_points: vec![AwbcResumePoint {
            function: AwbcFunctionId(0),
            block: AwbcBlockId(1),
            frame_layout: AwbcFrameLayoutId(0),
            kind: AwbcSafePointKind::Await,
        }],
        blocks: vec![
            AwbcBlock {
                owner: AwbcFunctionId(0),
                instructions: AwbcTableRange::new(0, 0),
                terminator: AwbcTerminator::Await {
                    handle: AwbcRegisterId(0),
                    binding: Some(AwbcPatternId(0)),
                    observer: None,
                    resume: AwbcResumePointId(0),
                },
                safe_point: AwbcSafePointKind::FlowEntry,
                source_map: None,
            },
            AwbcBlock {
                owner: AwbcFunctionId(0),
                instructions: AwbcTableRange::new(0, 0),
                terminator: AwbcTerminator::Return {
                    value: Some(AwbcRegisterId(1)),
                },
                safe_point: AwbcSafePointKind::Return,
                source_map: None,
            },
        ],
        functions: vec![AwbcFunction {
            definition: crate::plan::RuntimeFunctionDefinitionIdentity::from_accepted_identity(*blake3::hash(b"crates.arcweft-core.src.awbc.product_step.tests.direct_need_program.definition.0.v1\0").as_bytes()),
            semantic_role: crate::plan::RuntimeFunctionSemanticRole::Ordinary,
            public_id: Some(AwbcStringId(0)),
            kind: AwbcFunctionKind::Flow,
            signature: AwbcSignatureId(0),
            type_context: None,
            input_ownership: vec![AwbcFunctionInputOwnership::parameter(
                manual_awbc_formal_identity(
                    "arcweft-core.src.awbc.product_step.tests.direct_need_program.input-a",
                ),
                0,
                crate::plan::RuntimeFunctionParameterPassing::Affine,
            )],
            frame_layout: AwbcFrameLayoutId(0),
            blocks: AwbcTableRange::new(0, 2),
            entry_block: AwbcBlockId(0),
            flags: AwbcFunctionFlags::empty()
                .with(AwbcFunctionFlag::Deterministic)
                .with(AwbcFunctionFlag::MaySuspend),
        }],
        flow_bindings: vec![test_flow_binding()],
        flow_executables: vec![test_flow_executable()],
        entries: vec![crate::awbc::schema::AwbcEntry {
            runtime_id: crate::plan::EntryRuntimeId::canonical("main")
                .expect("test entry runtime ID is valid"),
            binding: crate::entry::EntryBindingIdentity::from_bytes([1; 32]),
            public_id: AwbcStringId(0),
            kind: crate::awbc::schema::AwbcEntryKind::Cli,
            target: crate::awbc::schema::AwbcEntryTarget::Function {
                function: AwbcFunctionId(0),
            },
            roles: crate::entry::RuntimeEntryRoles::None,
        }],
        ..AwbcProgram::default()
    }
}

fn typed_direct_need_program() -> AwbcProgram {
    let mut program = direct_need_program();
    let string_ty = AwbcTypeId(2);
    program.runtime_types[0] = AwbcRuntimeType::new(
        RuntimeSemanticTypeId::from_bytes([91; 32]),
        AwbcRuntimeTypeShape::Need(string_ty),
    );
    program.runtime_types.push(AwbcRuntimeType::new(
        RuntimeSemanticTypeId::from_bytes([92; 32]),
        AwbcRuntimeTypeShape::String,
    ));
    program.signatures[0].result = Some(string_ty);
    program.frame_layouts[0].slots[1].ty = string_ty;
    program.patterns[0] = AwbcPattern::Bind {
        target: AwbcRegisterId(1),
        mutable: false,
        expected: Some(string_ty),
    };
    program
}

fn need_producer_original(
    metadata: crate::task::NeedProducerTaskPlan,
    definition: crate::plan::RuntimeFunctionDefinitionIdentity,
) -> (crate::plan::RuntimePlan, crate::task::ExpectedTaskPlanKey) {
    use crate::plan::*;
    let item = metadata.payload_type();
    let need = RuntimeSemanticTypeId::from_bytes([0x90; 32]);
    let local_source = |marker| RuntimeLocalDeclarationSource::Binding {
        identity: [marker; 32],
        declaration: RuntimeLocalBindingDeclaration::new(
            RuntimeLocalBindingKind::PatternBinding,
            false,
            RuntimeLocalBindingStorage::Derived,
        ),
    };
    let mut builder = RuntimePlanBuilder::new();
    let admitted = builder
        .admit_type_batch(
            [
                RuntimePlanTypeSeed::new(item, RuntimePlanTypeProjection::String),
                RuntimePlanTypeSeed::new(need, RuntimePlanTypeProjection::Need(item)),
            ],
            [
                RuntimeLocalDeclarationSeed::new(local_source(0x92), need),
                RuntimeLocalDeclarationSeed::new(local_source(0x93), item),
            ],
        )
        .unwrap();
    let handle = admitted.local_ids()[0].clone();
    let result = admitted.local_ids()[1].clone();
    let function = builder
        .reserve_function_site_seed(RuntimeFunctionSiteDeclarationSeed {
            definition,
            role: RuntimeFunctionSemanticRole::Ordinary,
            function_type: None,
            inputs: Box::new([]),
            result: item,
            body_kind: RuntimeFunctionSiteBodyKind::Executable,
            effects: RuntimeEffectSet::empty(),
        })
        .unwrap();
    let coordinate = builder
        .task_plan_construction()
        .reserve_original_source()
        .unwrap();
    let binding = |ty, local| {
        RuntimePatternSeed::new(
            ty,
            RuntimePatternSeedKind::Bind {
                mutable: false,
                local,
            },
        )
    };
    let read = |ty, local| {
        RuntimeExprSeed::new(
            ty,
            RuntimeExprSeedKind::Local(RuntimeLocalReadSeed::new(
                local,
                crate::value::RuntimeLocalReadMode::Move,
            )),
        )
    };
    builder
        .define_function_site_seed(
            &function,
            RuntimeFunctionSiteBodySeed::Executable(RuntimeExecutableBodySeed {
                effects: RuntimeEffectSet::empty(),
                ops: Box::new([
                    RuntimeFlowOpSeed::StartNeedProducer {
                        binding: binding(need, handle.clone()),
                        target: RuntimeNeedProducerStartTargetSeed {
                            plan: metadata,
                            task_plan: coordinate.clone(),
                            arguments: Vec::new(),
                        },
                    },
                    RuntimeFlowOpSeed::Await {
                        binding: Some(binding(item, result.clone())),
                        target: RuntimeAwaitTargetSeed {
                            source: read(need, handle),
                        },
                        observers: Vec::new(),
                    },
                    RuntimeFlowOpSeed::ReturnExpr(read(item, result)),
                ]),
            }),
        )
        .unwrap();
    let original = builder.finish().unwrap();
    let expected = original.task_plan(&coordinate).unwrap().key().into();
    (original, expected)
}

fn need_producer_program(restart: AwbcTaskRestartPolicy) -> AwbcProgram {
    let item_ty = AwbcTypeId(1);
    let need_ty = AwbcTypeId(0);
    let item_identity = RuntimeSemanticTypeId::from_bytes([0x91; 32]);
    let contract_bytes = [0x45; 32];
    let contract = crate::task::NeedProducerContractDigest::from_bytes(contract_bytes);
    let site = crate::task::NeedProducerSiteDigest::from_bytes([0x46; 32]);
    let host_contract = crate::step::HostCallContractDigest::from_bytes(contract_bytes);
    let producer_plan = crate::task::NeedProducerTaskPlan::try_new(
        contract,
        site,
        crate::task::NeedProducerRequestProjection::ExternCapability {
            capability: crate::task::HostCapabilityId("probe".to_owned()),
            operation: "read".to_owned(),
            contract: host_contract,
            argument_names: Box::new([]),
        },
        Box::new([]),
        item_identity,
        crate::task::TaskPolicy::JoinSameKey,
        match restart {
            AwbcTaskRestartPolicy::Restartable => crate::task::HostRestartPolicy::Restartable,
            AwbcTaskRestartPolicy::MustBeQuiescent => {
                crate::task::HostRestartPolicy::MustBeQuiescent
            }
        },
        crate::task::TaskClass::Io,
        crate::task::TaskPriority(0),
        crate::task::CancelScopeId("flow".to_owned()),
    )
    .expect("test producer plan is internally consistent");
    let definition = crate::plan::RuntimeFunctionDefinitionIdentity::from_accepted_identity(*blake3::hash(b"crates.arcweft-core.src.awbc.product_step.tests.need_producer_program.definition.0.v1\0").as_bytes());
    let (original, expected) = need_producer_original(producer_plan, definition);
    let mut program = AwbcProgram {
        original_source: Some(original.task_source_artifact(Default::default()).unwrap()),
        strings: vec![
            "entry.main".to_owned(),
            "probe".to_owned(),
            "read".to_owned(),
            "flow".to_owned(),
        ],
        runtime_types: vec![
            AwbcRuntimeType::new(
                RuntimeSemanticTypeId::from_bytes([0x90; 32]),
                AwbcRuntimeTypeShape::Need(item_ty),
            ),
            AwbcRuntimeType::new(item_identity, AwbcRuntimeTypeShape::String),
        ],
        signatures: vec![
            AwbcSignature {
                params: Vec::new(),
                result: Some(item_ty),
                effects: AwbcEffectSetId(0),
            },
            AwbcSignature {
                params: Vec::new(),
                result: None,
                effects: AwbcEffectSetId(0),
            },
        ],
        frame_layouts: vec![AwbcFrameLayout {
            scopes: Vec::new(),
            slots: vec![
                AwbcFrameSlot {
                    name: None,
                    ty: need_ty,
                    role: AwbcFrameSlotRole::Temporary,
                    scope_depth: 0,
                },
                AwbcFrameSlot {
                    name: None,
                    ty: item_ty,
                    role: AwbcFrameSlotRole::ReturnValue,
                    scope_depth: 0,
                },
            ],
            max_scope_depth: 0,
        }],
        instructions: vec![AwbcInstruction::StartNeed {
            dst: AwbcRegisterId(0),
            plan: crate::awbc::schema::AwbcTaskPlanId(0),
            args: Vec::new(),
        }],
        patterns: vec![AwbcPattern::Bind {
            target: AwbcRegisterId(1),
            mutable: false,
            expected: Some(item_ty),
        }],
        resume_points: vec![AwbcResumePoint {
            function: AwbcFunctionId(0),
            block: AwbcBlockId(1),
            frame_layout: AwbcFrameLayoutId(0),
            kind: AwbcSafePointKind::Await,
        }],
        blocks: vec![
            AwbcBlock {
                owner: AwbcFunctionId(0),
                instructions: AwbcTableRange::new(0, 1),
                terminator: AwbcTerminator::Await {
                    handle: AwbcRegisterId(0),
                    binding: Some(AwbcPatternId(0)),
                    observer: None,
                    resume: AwbcResumePointId(0),
                },
                safe_point: AwbcSafePointKind::FlowEntry,
                source_map: None,
            },
            AwbcBlock {
                owner: AwbcFunctionId(0),
                instructions: AwbcTableRange::new(1, 0),
                terminator: AwbcTerminator::Return {
                    value: Some(AwbcRegisterId(1)),
                },
                safe_point: AwbcSafePointKind::Return,
                source_map: None,
            },
        ],
        functions: vec![AwbcFunction {
            definition,
            semantic_role: crate::plan::RuntimeFunctionSemanticRole::Ordinary,
            public_id: Some(AwbcStringId(0)),
            kind: AwbcFunctionKind::Flow,
            signature: AwbcSignatureId(0),
            type_context: None,
            input_ownership: Vec::new(),
            frame_layout: AwbcFrameLayoutId(0),
            blocks: AwbcTableRange::new(0, 2),
            entry_block: AwbcBlockId(0),
            flags: AwbcFunctionFlags::empty()
                .with(AwbcFunctionFlag::Deterministic)
                .with(AwbcFunctionFlag::MaySuspend),
        }],
        task_plans: vec![AwbcTaskPlan {
            class: AwbcTaskClass::Io,
            priority: 0,
            cancel_scope: AwbcStringId(3),
            policy: AwbcTaskPolicy::JoinSameKey,
            handle_type: crate::task::TaskHandleType::Need { payload: item_ty },
            execution: crate::awbc::schema::AwbcTaskPlanExecution::Host(
                crate::awbc::schema::AwbcHostTaskPlan {
                    signature: AwbcSignatureId(1),
                    request: AwbcTaskRequestProjection::ExternCapability {
                        capability: AwbcStringId(1),
                        operation: AwbcStringId(2),
                        contract: host_contract,
                    },
                    arguments: Vec::<AwbcHostArgument>::new(),
                    kind: AwbcHostTaskPlanKind::NeedProducer {
                        plan: expected,
                        contract,
                        site,
                        restart,
                    },
                },
            ),
        }],
        flow_bindings: vec![test_flow_binding()],
        flow_executables: vec![test_flow_executable()],
        entries: vec![crate::awbc::schema::AwbcEntry {
            runtime_id: crate::plan::EntryRuntimeId::canonical("main")
                .expect("test entry runtime ID is valid"),
            binding: crate::entry::EntryBindingIdentity::from_bytes([1; 32]),
            public_id: AwbcStringId(0),
            kind: crate::awbc::schema::AwbcEntryKind::Cli,
            target: crate::awbc::schema::AwbcEntryTarget::Function {
                function: AwbcFunctionId(0),
            },
            roles: crate::entry::RuntimeEntryRoles::None,
        }],
        ..AwbcProgram::default()
    };
    program.canonicalize_string_table();
    program
}

fn producer_task_event(
    generation: GenerationId,
    correlation: crate::task::TaskCorrelation,
    revision: u64,
    kind: TaskEventKind,
) -> TaskEvent {
    assert_eq!(correlation.generation, generation);
    TaskEvent {
        correlation,
        cursor: crate::task::TaskPublicationCursor {
            logical_epoch: LogicalEpoch(13),
            sequence: TaskSequence(revision),
        },
        kind,
    }
}

fn await_many_items() -> RuntimeValue {
    RuntimeValue::Seq(crate::value::RuntimeSeq::values(vec![
        RuntimeValue::String("one".to_owned()),
        RuntimeValue::String("two".to_owned()),
        RuntimeValue::String("three".to_owned()),
    ]))
}

fn await_many_executor(
    program: &AwbcProgram,
    items: RuntimeValue,
    generation: GenerationId,
) -> AwbcProductStepExecutor {
    AwbcProductStepExecutor::for_function_invocation_with_generation(
        program.clone(),
        AwbcEntryId(0),
        AwbcFunctionId(0),
        [RuntimeFlowParameterBinding {
            parameter: crate::entry::FlowParameterCoordinate::from_position(0),
            value: items,
        }],
        64,
        generation,
    )
    .expect("AwaitMany Product executor starts")
}

enum ResultFanoutExecutor {
    Native(Box<crate::engine::Engine>),
    Product(Box<AwbcProductStepExecutor>),
}

impl ResultFanoutExecutor {
    fn base_need(&self) -> Option<NeedId> {
        match self {
            Self::Native(engine) => match &engine.fiber().frame.status {
                FlowFiberStatus::WaitingMany(crate::engine::WaitingManyStatus::Native(state)) => {
                    Some(state.base.need_id())
                }
                _ => None,
            },
            Self::Product(executor) => match &executor.fiber.suspension.as_ref()?.reason {
                crate::awbc::fiber::FiberSuspensionReason::AwaitMany(state) => state
                    .base
                    .as_ref()
                    .map(crate::task::RuntimeNeedHandle::need_id),
                _ => None,
            },
        }
    }

    fn step(
        mut self,
        input: RuntimeStepInput,
        restore: bool,
    ) -> (Self, crate::step::RuntimeStepResult) {
        let mut events = input
            .task_events
            .iter()
            .map(crate::task::RuntimeTaskIngress::event)
            .collect::<Vec<_>>();
        events.sort_by_key(|event| event.publication_order());
        let expected = events
            .into_iter()
            .map(|event| crate::task::TaskDelivery {
                task_id: event.correlation.task_id,
                cursor: event.cursor,
            })
            .collect::<Vec<_>>();
        let output = match &mut self {
            Self::Native(engine) => engine.step(input, RuntimeStepOptions::default()),
            Self::Product(executor) => executor.step(input, RuntimeStepOptions::default()),
        };
        assert_ne!(
            output.stop_reason,
            RuntimeStepStopReason::Failed,
            "{:?}",
            output.output.diagnostics
        );
        assert_eq!(output.output.task_deliveries, expected);
        assert!(
            output.output.diagnostics.is_empty(),
            "{:?}",
            output.output.diagnostics
        );
        match &self {
            Self::Native(engine) => {
                assert!(
                    !matches!(engine.fiber().frame.status, FlowFiberStatus::Failed(_)),
                    "{:?}",
                    output.output.diagnostics
                );
            }
            Self::Product(executor) => assert_ne!(executor.fiber.status, FiberStatus::Trapped),
        }
        if restore {
            let Self::Product(executor) = self else {
                panic!("public save belongs to Product")
            };
            let live = executor.snapshot_for_save().expect("Result fanout save");
            let saved =
                AwbcProductExecutorSaveSnapshot::from_live(&live, executor.admitted_program())
                    .unwrap();
            let encoded = serde_json::to_vec(&saved).unwrap();
            let decoded: AwbcProductExecutorSaveSnapshot =
                serde_json::from_slice(&encoded).unwrap();
            let live = decoded
                .into_live_for_program(executor.admitted_program())
                .unwrap();
            self = Self::Product(Box::new((*executor).restore_snapshot_owned(live).unwrap()));
        }
        (self, output)
    }
}

#[test]
fn await_many_original_request_operation_is_identical_in_native_and_decoded_awbc() {
    use crate::task::{HostTaskRequest, HostTaskTemplateOperation, ShaderRequest};

    let generation = GenerationId::new(7);
    let output = AwaitManyFixtureOutput::Sequence;
    for operation in [
        HostTaskTemplateOperation::ShaderCompile,
        HostTaskTemplateOperation::Custom {
            capability: "shader".into(),
            operation: "compile".into(),
        },
    ] {
        let plan = await_many_original_program_with_child_request(output, false, operation.clone());
        let invocation = plan
            .clone()
            .seal_flow_invocation(
                crate::plan::FlowRuntimeId::canonical("main").unwrap(),
                [RuntimeFlowParameterBinding {
                    parameter: crate::entry::FlowParameterCoordinate::from_position(0),
                    value: await_many_items(),
                }],
            )
            .unwrap();
        let native = ResultFanoutExecutor::Native(Box::new(
            crate::engine::Engine::for_flow_invocation_with_generation(invocation, generation)
                .unwrap(),
        ));
        let program = await_many_product_program_from_original(plan, output);
        let bytes = program.encode_canonical().unwrap();
        let decoded =
            AwbcProgram::decode_canonical(&bytes, crate::awbc::codec::AwbcDecodeBudget::default())
                .unwrap();
        let awbc = ResultFanoutExecutor::Product(Box::new(await_many_executor(
            &decoded,
            await_many_items(),
            generation,
        )));

        let expected: Vec<_> = ["one", "two", "three"]
            .into_iter()
            .map(|id| match operation {
                HostTaskTemplateOperation::ShaderCompile => {
                    HostTaskRequest::ShaderCompile(ShaderRequest {
                        id: id.into(),
                        entry: None,
                    })
                }
                _ => HostTaskRequest::custom_with_named_args(
                    "shader",
                    "compile",
                    [RuntimePayload::new(RuntimeValue::String(id.into()))],
                    [],
                ),
            })
            .collect();
        for executor in [native, awbc] {
            let (_, result) = executor.step(RuntimeStepInput::default(), false);
            let requests: Vec<_> = result
                .output
                .requests
                .tasks
                .iter()
                .map(|task| task.spec().request.as_host().unwrap())
                .collect();
            assert_eq!(requests, expected.iter().collect::<Vec<_>>());
        }
    }
}

#[test]
fn await_many_result_aggregation_runs_native_and_product_with_ordered_errors_and_public_restore() {
    for backend in 0..3 {
        for case in 0..3 {
            let generation = GenerationId::new(7);
            let items = if case == 0 {
                crate::value::runtime_sequence_values(vec![])
            } else {
                await_many_items()
            };
            let mut executor = if backend == 0 {
                let plan = await_many_original_program_for(AwaitManyFixtureOutput::Result);
                let invocation = plan
                    .seal_flow_invocation(
                        crate::plan::FlowRuntimeId::canonical("main").unwrap(),
                        [RuntimeFlowParameterBinding {
                            parameter: crate::entry::FlowParameterCoordinate::from_position(0),
                            value: items,
                        }],
                    )
                    .unwrap();
                ResultFanoutExecutor::Native(Box::new(
                    crate::engine::Engine::for_flow_invocation_with_generation(
                        invocation, generation,
                    )
                    .unwrap(),
                ))
            } else {
                let program = await_many_product_program_for(AwaitManyFixtureOutput::Result);
                ResultFanoutExecutor::Product(Box::new(await_many_executor(
                    &program, items, generation,
                )))
            };
            let mut next_child = 0;
            let mut base = None;
            let mut pending = vec![];
            let mut result = None;
            for _ in 0..32 {
                let (updated, step) = executor.step(
                    RuntimeStepInput {
                        task_events: std::mem::take(&mut pending),
                        ..RuntimeStepInput::default()
                    },
                    backend == 2,
                );
                executor = updated;
                base = base.or_else(|| executor.base_need());
                for task in &step.output.requests.tasks {
                    let index = next_child;
                    next_child += 1;
                    let value = if case == 2 && index > 0 {
                        RuntimeValue::result_err(RuntimeValue::String(format!("failure-{index}")))
                    } else {
                        RuntimeValue::result_ok(RuntimeValue::String(format!("value-{index}")))
                    };
                    pending.push(
                        producer_task_event(
                            generation,
                            task.handle().correlation,
                            1,
                            TaskEventKind::Ready(RuntimePayload::new(value)),
                        )
                        .into(),
                    );
                }
                pending.reverse();
                for event in step.output.flow_events {
                    if let crate::plan::FlowEvent::AwaitReady {
                        need,
                        value: Some(value),
                    } = event
                        && (base == Some(need) || case == 0)
                    {
                        assert!(
                            result.replace(value.into_value()).is_none(),
                            "aggregate publishes once"
                        );
                    }
                }
                if result.is_some() {
                    break;
                }
            }
            let expected = if case == 2 {
                RuntimeValue::result_err(RuntimeValue::String("failure-1".into()))
            } else {
                RuntimeValue::result_ok(crate::value::runtime_sequence_values(
                    (0..if case == 0 { 0 } else { 3 })
                        .map(|index| RuntimeValue::String(format!("value-{index}")))
                        .collect(),
                ))
            };
            assert_eq!(result, Some(expected), "backend={backend}, case={case}");
            assert_eq!(next_child, if case == 0 { 0 } else { 3 });
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum AwaitManyFixtureOutput {
    Sequence,
    Result,
}

#[test]
fn program_child_result_fanout_binds_retires_and_survives_each_public_restore() {
    for backend in 0..3 {
        for case in 0..3 {
            let items = if case == 0 {
                crate::value::runtime_sequence_values(vec![])
            } else {
                await_many_items()
            };
            let mut executor = if backend == 0 {
                let plan =
                    await_many_original_program_with_thread(AwaitManyFixtureOutput::Result, true);
                let invocation = plan
                    .seal_flow_invocation(
                        crate::plan::FlowRuntimeId::canonical("main").unwrap(),
                        [RuntimeFlowParameterBinding {
                            parameter: crate::entry::FlowParameterCoordinate::from_position(0),
                            value: items,
                        }],
                    )
                    .unwrap();
                ResultFanoutExecutor::Native(Box::new(
                    crate::engine::Engine::for_flow_invocation_with_generation(
                        invocation,
                        GenerationId::new(7),
                    )
                    .unwrap(),
                ))
            } else {
                let program =
                    await_many_product_program_with_thread(AwaitManyFixtureOutput::Result, true);
                ResultFanoutExecutor::Product(Box::new(
                    AwbcProductStepExecutor::for_function_invocation_with_generation(
                        program,
                        AwbcEntryId(0),
                        AwbcFunctionId(3),
                        [RuntimeFlowParameterBinding {
                            parameter: crate::entry::FlowParameterCoordinate::from_position(0),
                            value: items,
                        }],
                        64,
                        GenerationId::new(7),
                    )
                    .unwrap(),
                ))
            };
            let expected = if case == 2 {
                RuntimeValue::result_err(RuntimeValue::String("failure-1".into()))
            } else {
                RuntimeValue::result_ok(crate::value::runtime_sequence_values(
                    (0..if case == 0 { 0 } else { 3 })
                        .map(|index| RuntimeValue::String(format!("value-{index}")))
                        .collect(),
                ))
            };
            let mut program_task = None;
            let mut host_children = 0;
            let mut child_results = BTreeMap::new();
            let mut completion = None;
            let mut publications = Vec::new();
            let mut pending = vec![];
            let mut saw_child_wait = false;
            for _ in 0..256 {
                let (updated, step) = executor.step(
                    RuntimeStepInput {
                        task_events: std::mem::take(&mut pending),
                        ..RuntimeStepInput::default()
                    },
                    backend == 2,
                );
                executor = updated;
                if let ResultFanoutExecutor::Product(product) = &executor {
                    saw_child_wait |= product.child_fibers.iter().any(|child| {
                        matches!(child.owner, ProductChildFiberOwner::Program { .. })
                            && child.fiber.suspension.as_ref().is_some_and(|suspension| {
                                matches!(
                                    suspension.reason,
                                    crate::awbc::fiber::FiberSuspensionReason::AwaitMany(_)
                                )
                            })
                    });
                }
                let mut program_dispatched = false;
                for task in &step.output.requests.tasks {
                    if matches!(&task.spec().request, crate::task::TaskRequest::Program(_)) {
                        assert!(!std::mem::replace(&mut program_dispatched, true));
                        if let Some(original) = &program_task {
                            assert_eq!(
                                backend, 2,
                                "only a restored session presents the receipt again"
                            );
                            assert_eq!(
                                task, original,
                                "the restored receipt retains the same launch"
                            );
                        } else {
                            program_task = Some(task.clone());
                        }
                        continue;
                    }
                    let index = host_children;
                    host_children += 1;
                    let value = if case == 2 && index > 0 {
                        RuntimeValue::result_err(RuntimeValue::String(format!("failure-{index}")))
                    } else {
                        RuntimeValue::result_ok(RuntimeValue::String(format!("value-{index}")))
                    };
                    let correlation = task.handle().correlation;
                    child_results.insert(correlation.need, value.clone());
                    pending.push(
                        producer_task_event(
                            correlation.generation,
                            correlation,
                            1,
                            TaskEventKind::Ready(value.into()),
                        )
                        .into(),
                    );
                }
                pending.reverse();
                assert!(step.output.requests.program_task_completions.len() <= 1);
                for report in &step.output.requests.program_task_completions {
                    assert_eq!(
                        report.terminal(),
                        &crate::task::ProgramTaskTerminal::Completed
                    );
                    assert_eq!(report.handle(), program_task.as_ref().unwrap().handle());
                    if let Some(previous) = &completion {
                        assert_eq!(backend, 2);
                        assert!(program_dispatched);
                        assert_eq!(report, previous);
                    } else {
                        completion = Some(report.clone());
                    }
                }
                for event in step.output.flow_events {
                    if let crate::plan::FlowEvent::AwaitReady {
                        need,
                        value: Some(value),
                    } = event
                    {
                        if let Some(expected_child) = child_results.get(&need) {
                            assert_eq!(value.value(), expected_child);
                            continue;
                        }
                        assert_eq!(value.value(), &expected, "backend={backend}, case={case}");
                        assert!(
                            !publications.contains(&need),
                            "each aggregate publishes once"
                        );
                        publications.push(need);
                    }
                }
                if program_task
                    .as_ref()
                    .is_some_and(|task| publications.contains(&task.handle().correlation.need))
                    && completion.is_some()
                {
                    break;
                }
            }
            let program_need = program_task
                .expect("actual Program start")
                .handle()
                .correlation
                .need;
            assert_eq!(host_children, if case == 0 { 0 } else { 3 });
            assert!(
                completion.is_some(),
                "actual child result retires: backend={backend}, case={case}, publications={publications:?}"
            );
            assert_eq!(
                publications.len(),
                2,
                "child fanout and parent Program await"
            );
            assert!(
                publications.contains(&program_need),
                "parent consumes the Program result"
            );
            if backend != 0 && case != 0 {
                assert!(
                    saw_child_wait,
                    "actual Program child runs deferred AwaitMany"
                );
            }
        }
    }
}

fn await_many_original_program_for(output: AwaitManyFixtureOutput) -> crate::plan::RuntimePlan {
    await_many_original_program_with_thread(output, false)
}

fn await_many_original_program_with_thread(
    output: AwaitManyFixtureOutput,
    threaded: bool,
) -> crate::plan::RuntimePlan {
    await_many_original_program_with_child_request(
        output,
        threaded,
        crate::task::HostTaskTemplateOperation::Custom {
            capability: "probe".into(),
            operation: "read".into(),
        },
    )
}

#[expect(
    clippy::too_many_lines,
    reason = "one Source fixture keeps root and independently scheduled fanout contracts together"
)]
fn await_many_original_program_with_child_request(
    output: AwaitManyFixtureOutput,
    threaded: bool,
    child_request: crate::task::HostTaskTemplateOperation,
) -> crate::plan::RuntimePlan {
    use crate::plan::*;
    use crate::task::{
        CancelScopeId, HostCapabilityId, NeedProducerContractDigest, NeedProducerDefinition,
        NeedProducerFamily, NeedProducerSiteDigest, RuntimeHostArgumentTemplate,
        RuntimeRequestRoleIdentity, TaskClass, TaskPolicy, TaskPriority,
    };
    use crate::value::RuntimeLocalReadMode;
    let unit = RuntimeSemanticTypeId::from_bytes([0x90; 32]);
    let string = RuntimeSemanticTypeId::from_bytes([0x91; 32]);
    let sequence = RuntimeSemanticTypeId::from_bytes([0x92; 32]);
    let child_result = RuntimeSemanticTypeId::from_bytes([0xb0; 32]);
    let aggregate_result = RuntimeSemanticTypeId::from_bytes([0xb1; 32]);
    let handle = RuntimeSemanticTypeId::from_bytes([0xb3; 32]);
    let sequence_tuple = RuntimeSemanticTypeId::from_bytes([0xb2; 32]);
    let string_tuple = RuntimeSemanticTypeId::from_bytes([0x94; 32]);
    let parameter = manual_awbc_formal_identity(
        "arcweft-core.src.awbc.product_step.tests.await_many_product_program.input-a",
    );
    let mut builder = RuntimePlanBuilder::new();
    let mut types = vec![
        RuntimePlanTypeSeed::new(unit, RuntimePlanTypeProjection::Unit),
        RuntimePlanTypeSeed::new(string, RuntimePlanTypeProjection::String),
        RuntimePlanTypeSeed::new(
            sequence,
            RuntimePlanTypeProjection::Sequence {
                kind: RuntimePlanSequenceKind::Vec,
                item: string,
            },
        ),
    ];
    if output == AwaitManyFixtureOutput::Result {
        types.extend([
            RuntimePlanTypeSeed::new(
                string_tuple,
                RuntimePlanTypeProjection::Tuple(Box::new([string])),
            ),
            RuntimePlanTypeSeed::new(
                sequence_tuple,
                RuntimePlanTypeProjection::Tuple(Box::new([sequence])),
            ),
            RuntimePlanTypeSeed::new(
                child_result,
                RuntimePlanTypeProjection::Result {
                    value: string,
                    error: string,
                    value_payload: string_tuple,
                    error_payload: string_tuple,
                },
            ),
            RuntimePlanTypeSeed::new(
                aggregate_result,
                RuntimePlanTypeProjection::Result {
                    value: sequence,
                    error: string,
                    value_payload: sequence_tuple,
                    error_payload: string_tuple,
                },
            ),
        ]);
    }
    if threaded {
        assert_eq!(output, AwaitManyFixtureOutput::Result);
        types.push(RuntimePlanTypeSeed::new(
            handle,
            RuntimePlanTypeProjection::ThreadHandle(aggregate_result),
        ));
    }
    let local = |identity, ty| {
        RuntimeLocalDeclarationSeed::new(
            RuntimeLocalDeclarationSource::Binding {
                identity: [identity; 32],
                declaration: RuntimeLocalBindingDeclaration::new(
                    RuntimeLocalBindingKind::PatternBinding,
                    false,
                    RuntimeLocalBindingStorage::Derived,
                ),
            },
            ty,
        )
    };
    let mut locals = vec![
        RuntimeLocalDeclarationSeed::new(
            RuntimeLocalDeclarationSource::Parameter(parameter),
            sequence,
        ),
        local(0xa2, string),
    ];
    if output == AwaitManyFixtureOutput::Result {
        locals.push(local(0xb5, aggregate_result));
    }
    if threaded {
        locals.push(local(0xb6, handle));
    }
    let admitted = builder.admit_type_batch(types, locals).unwrap();
    let source = admitted.local_ids()[0].clone();
    let item = admitted.local_ids()[1].clone();
    let base = builder
        .task_plan_construction()
        .reserve_original_source()
        .unwrap();
    let child = builder
        .task_plan_construction()
        .reserve_original_source()
        .unwrap();
    let template = |coordinate, family, function, site, payload: RuntimeSemanticTypeId, args| {
        RuntimeNeedProducerTemplateSeed {
            definition: NeedProducerDefinition {
                function: RuntimeFunctionDefinitionIdentity::from_accepted_identity([function; 32]),
                family,
                contract: NeedProducerContractDigest::from_bytes([0x95; 32]),
                plan: coordinate,
                producer_site: NeedProducerSiteDigest::from_bytes([site; 32]),
                handle_type: crate::task::TaskHandleType::Need {
                    payload: crate::task::RuntimeTypeSemanticDigest::from_bytes(
                        *payload.as_bytes(),
                    ),
                },
                class: TaskClass::Io,
                priority: TaskPriority(0),
                cancel_scope: CancelScopeId("flow".into()),
                policy: TaskPolicy::JoinSameKey,
                debug_label: "product-await-many".into(),
            },
            request: RuntimeHostTaskRequestTemplateSeed {
                operation: if family == NeedProducerFamily::AwaitManyChild {
                    child_request.clone()
                } else {
                    crate::task::HostTaskTemplateOperation::Custom {
                        capability: HostCapabilityId("probe".into()),
                        operation: "read".into(),
                    }
                },
                args,
            },
        }
    };
    let result_binding = (output == AwaitManyFixtureOutput::Result).then(|| {
        RuntimePatternSeed::new(
            aggregate_result,
            RuntimePatternSeedKind::Bind {
                local: admitted.local_ids()[2].clone(),
                mutable: false,
            },
        )
    });
    let mut ops = vec![RuntimeFlowOpSeed::AwaitMany {
        binding: result_binding.clone(),
        target: RuntimeAwaitManyTargetSeed {
            source: RuntimeExprSeed::new(
                sequence,
                RuntimeExprSeedKind::Local(RuntimeLocalReadSeed::new(
                    source.clone(),
                    RuntimeLocalReadMode::Move,
                )),
            ),
            item_binding: item.clone(),
            limit: 3,
            base: template(
                base,
                NeedProducerFamily::AwaitManyBase,
                0xa0,
                0x96,
                if output == AwaitManyFixtureOutput::Result {
                    aggregate_result
                } else {
                    sequence
                },
                vec![],
            ),
            child: template(
                child,
                NeedProducerFamily::AwaitManyChild,
                0xa1,
                0x98,
                if output == AwaitManyFixtureOutput::Result {
                    child_result
                } else {
                    string
                },
                vec![RuntimeHostArgumentTemplate::positional(
                    RuntimeRequestRoleIdentity::from_accepted_identity([0xa3; 32]),
                    RuntimeExprSeed::new(
                        string,
                        RuntimeExprSeedKind::Local(RuntimeLocalReadSeed::new(
                            item,
                            RuntimeLocalReadMode::Copy,
                        )),
                    ),
                )],
            ),
        },
        pending: vec![],
    }];
    if threaded {
        ops.push(RuntimeFlowOpSeed::ReturnExpr(RuntimeExprSeed::new(
            aggregate_result,
            RuntimeExprSeedKind::Local(RuntimeLocalReadSeed::new(
                admitted.local_ids()[2].clone(),
                RuntimeLocalReadMode::Move,
            )),
        )));
        let coordinate = builder
            .task_plan_construction()
            .reserve_original_source()
            .unwrap();
        ops = vec![
            RuntimeFlowOpSeed::ProgramTask {
                template: crate::plan::RuntimeProgramTaskTemplate {
                    delivery: crate::task::ProgramTaskDelivery::HostMetadata,
                    effects: crate::plan::RuntimeEffectSet::empty(),
                    captures: vec![crate::plan::RuntimeProgramTaskCapture::copy(source.clone())],
                    producer: NeedProducerDefinition {
                        function: RuntimeFunctionDefinitionIdentity::from_accepted_identity(
                            [0xb4; 32],
                        ),
                        family: NeedProducerFamily::StructuredTaskPlan,
                        contract: NeedProducerContractDigest::from_bytes([0xb7; 32]),
                        plan: coordinate,
                        producer_site: NeedProducerSiteDigest::from_bytes([0xb8; 32]),
                        handle_type: crate::task::TaskHandleType::ThreadHandle {
                            payload: crate::task::RuntimeTypeSemanticDigest::from_bytes(
                                *aggregate_result.as_bytes(),
                            ),
                        },
                        class: TaskClass::Cpu,
                        priority: TaskPriority(0),
                        cancel_scope: CancelScopeId("flow".into()),
                        policy: TaskPolicy::AlwaysStart,
                        debug_label: "Result fanout child".into(),
                    },
                    body: crate::plan::RuntimeProgramTaskBody::Flow(ops),
                },
                name: None,
                binding: RuntimePatternSeed::new(
                    handle,
                    RuntimePatternSeedKind::Bind {
                        local: admitted.local_ids()[3].clone(),
                        mutable: false,
                    },
                ),
            },
            RuntimeFlowOpSeed::Await {
                binding: result_binding,
                target: RuntimeAwaitTargetSeed {
                    source: RuntimeExprSeed::new(
                        handle,
                        RuntimeExprSeedKind::Local(RuntimeLocalReadSeed::new(
                            admitted.local_ids()[3].clone(),
                            RuntimeLocalReadMode::Move,
                        )),
                    ),
                },
                observers: vec![],
            },
            RuntimeFlowOpSeed::ReturnExpr(RuntimeExprSeed::new(
                unit,
                RuntimeExprSeedKind::Value(RuntimeValue::Unit),
            )),
        ];
    }
    let flow = FlowRuntimeId::canonical("main").unwrap();
    builder
        .push_flow_schema(crate::entry::RuntimeFlowSchema {
            flow: flow.clone(),
            parameters: vec![crate::entry::RuntimeFlowExecutableParameter {
                identity: parameter,
                coordinate: crate::entry::FlowParameterCoordinate::from_position(0),
                name: Some("items".into()),
                mode: crate::entry::RuntimeFlowParameterMode::Owned,
                passing: RuntimeFunctionParameterPassing::Affine,
                semantic_identity: sequence,
            }],
        })
        .unwrap();
    let launch_effects = if threaded {
        RuntimeEffectSet::try_from_effects([arcweft_id::EffectId::parse("control.spawn").unwrap()])
            .unwrap()
    } else {
        RuntimeEffectSet::empty()
    };
    builder.push_flow_seed(RuntimeFlowSeed::new(
        flow,
        RuntimeFunctionSiteDeclarationSeed::flow(
            RuntimeFunctionDefinitionIdentity::from_accepted_identity(*blake3::hash(b"crates.arcweft-core.src.awbc.product_step.tests.await_many_product_program.definition.0.v1\0").as_bytes()),
            None,
            Box::new([RuntimeFunctionInputBindingSeed {
                transfer: RuntimeFunctionInputTransfer::Formal,
                origin: RuntimeFunctionInputOrigin::Parameter(parameter),
                source: RuntimeFunctionInputSource::Parameter { position: 0, passing: RuntimeFunctionParameterPassing::Affine },
                input_local: source.clone(),
                pattern: RuntimePatternSeed::new(sequence, RuntimePatternSeedKind::Bind { local: source.clone(), mutable: false }),
                ownership: crate::value::ownership::RuntimeValueOwnershipRequirement::Owned,
                unrestricted_bindings: Box::new([]),
            }]),
            unit,
            launch_effects.clone(),
        ),
        RuntimeExecutableBodySeed {
            effects: launch_effects,
            ops: ops.into_boxed_slice(),
        },
    )).unwrap();
    builder.finish().unwrap()
}
fn await_many_product_program() -> AwbcProgram {
    await_many_product_program_for(AwaitManyFixtureOutput::Sequence)
}

fn await_many_product_program_for(output: AwaitManyFixtureOutput) -> AwbcProgram {
    await_many_product_program_with_thread(output, false)
}

fn await_many_product_program_with_thread(
    output: AwaitManyFixtureOutput,
    threaded: bool,
) -> AwbcProgram {
    await_many_product_program_from_original(
        await_many_original_program_with_thread(output, threaded),
        output,
    )
}

#[expect(
    clippy::too_many_lines,
    reason = "one Source-backed fixture keeps payload rows, request kernels and original task keys together"
)]
fn await_many_product_program_from_original(
    original: crate::plan::RuntimePlan,
    output: AwaitManyFixtureOutput,
) -> AwbcProgram {
    let first = &original
        .function_sites()
        .iter()
        .next()
        .unwrap()
        .body()
        .executable()
        .unwrap()
        .ops()[0];
    let (fanout, thread) = match first {
        crate::plan::FlowOp::ProgramTask {
            template:
                crate::plan::RuntimeProgramTaskTemplate {
                    body: crate::plan::RuntimeProgramTaskBody::Flow(body),
                    producer,
                    captures,
                    ..
                },
            ..
        } => (&body[0], Some((producer, captures))),
        op => (op, None),
    };
    let crate::plan::FlowOp::AwaitMany { target, .. } = fanout else {
        unreachable!()
    };
    let item_ty = AwbcTypeId(1);
    let sequence_ty = AwbcTypeId(2);
    let child_namespace = target.child.request.operation.capability();
    let (child_capability, child_string) = if child_namespace == "probe" {
        (AwbcStringId(1), "read")
    } else {
        (AwbcStringId(2), child_namespace)
    };
    let mut program = AwbcProgram {
        strings: vec![
            "entry.main".to_owned(),
            "probe".to_owned(),
            child_string.to_owned(),
            "flow".to_owned(),
        ],
        runtime_types: vec![
            AwbcRuntimeType::new(
                RuntimeSemanticTypeId::from_bytes([0x90; 32]),
                AwbcRuntimeTypeShape::Unit,
            ),
            AwbcRuntimeType::new(
                RuntimeSemanticTypeId::from_bytes([0x91; 32]),
                AwbcRuntimeTypeShape::String,
            ),
            AwbcRuntimeType::new(
                RuntimeSemanticTypeId::from_bytes([0x92; 32]),
                AwbcRuntimeTypeShape::Sequence {
                    kind: crate::plan::RuntimePlanSequenceKind::Vec,
                    item: item_ty,
                },
            ),
            AwbcRuntimeType::new(
                RuntimeSemanticTypeId::from_bytes([0x93; 32]),
                AwbcRuntimeTypeShape::Tuple(vec![]),
            ),
            AwbcRuntimeType::new(
                RuntimeSemanticTypeId::from_bytes([0x94; 32]),
                AwbcRuntimeTypeShape::Tuple(vec![item_ty]),
            ),
        ],
        signatures: vec![
            AwbcSignature {
                params: vec![sequence_ty],
                result: None,
                effects: AwbcEffectSetId(0),
            },
            AwbcSignature {
                params: vec![item_ty],
                result: None,
                effects: AwbcEffectSetId(0),
            },
            AwbcSignature {
                params: vec![],
                result: None,
                effects: AwbcEffectSetId(0),
            },
            AwbcSignature {
                params: vec![],
                result: Some(AwbcTypeId(3)),
                effects: AwbcEffectSetId(0),
            },
            AwbcSignature {
                params: vec![item_ty],
                result: Some(AwbcTypeId(4)),
                effects: AwbcEffectSetId(0),
            },
        ],
        frame_layouts: vec![AwbcFrameLayout {
            scopes: Vec::new(),
            slots: vec![AwbcFrameSlot {
                name: None,
                ty: sequence_ty,
                role: AwbcFrameSlotRole::Parameter,
                scope_depth: 0,
            }],
            max_scope_depth: 0,
        }],
        resume_points: vec![AwbcResumePoint {
            function: AwbcFunctionId(0),
            block: AwbcBlockId(1),
            frame_layout: AwbcFrameLayoutId(0),
            kind: AwbcSafePointKind::AwaitMany,
        }],
        blocks: vec![
            AwbcBlock {
                owner: AwbcFunctionId(0),
                instructions: AwbcTableRange::new(0, 0),
                terminator: AwbcTerminator::AwaitMany {
                    plan: crate::awbc::schema::AwbcTaskPlanId(0),
                    source: AwbcRegisterId(0),
                    binding: None,
                    resume: AwbcResumePointId(0),
                },
                safe_point: AwbcSafePointKind::FlowEntry,
                source_map: None,
            },
            AwbcBlock {
                owner: AwbcFunctionId(0),
                instructions: AwbcTableRange::new(0, 0),
                terminator: AwbcTerminator::Return { value: None },
                safe_point: AwbcSafePointKind::Return,
                source_map: None,
            },
        ],
        functions: vec![AwbcFunction {
            definition: crate::plan::RuntimeFunctionDefinitionIdentity::from_accepted_identity(*blake3::hash(b"crates.arcweft-core.src.awbc.product_step.tests.await_many_product_program.definition.0.v1\0").as_bytes()),
            semantic_role: crate::plan::RuntimeFunctionSemanticRole::Ordinary,
            public_id: Some(AwbcStringId(0)),
            kind: AwbcFunctionKind::Flow,
            signature: AwbcSignatureId(0),
            type_context: None,
            input_ownership: vec![AwbcFunctionInputOwnership::parameter(
                manual_awbc_formal_identity(
                    "arcweft-core.src.awbc.product_step.tests.await_many_product_program.input-a",
                ),
                0,
                crate::plan::RuntimeFunctionParameterPassing::Affine,
            )],
            frame_layout: AwbcFrameLayoutId(0),
            blocks: AwbcTableRange::new(0, 2),
            entry_block: AwbcBlockId(0),
            flags: AwbcFunctionFlags::empty()
                .with(AwbcFunctionFlag::Deterministic)
                .with(AwbcFunctionFlag::MaySuspend),
        }],
        task_plans: vec![AwbcTaskPlan {
            class: AwbcTaskClass::Io,
            priority: 0,
            cancel_scope: AwbcStringId(3),
            policy: AwbcTaskPolicy::JoinSameKey,
            handle_type: crate::task::TaskHandleType::Need { payload: if output == AwaitManyFixtureOutput::Result { AwbcTypeId(7) } else { sequence_ty } },
            execution: crate::awbc::schema::AwbcTaskPlanExecution::Host(
                crate::awbc::schema::AwbcHostTaskPlan {
                    signature: AwbcSignatureId(2),
                            request: AwbcTaskRequestProjection::SourceTemplate {
                        capability: AwbcStringId(1),
                    },
                            arguments: vec![],
                            kind: AwbcHostTaskPlanKind::AwaitMany {
                        contract: target.base.definition.contract,
                        site: target.base.definition.producer_site,
                        plan: original.task_plan(&target.base.definition.plan).unwrap().key(),
                        child: crate::awbc::schema::AwbcTaskPlanId(1),
                        captures: vec![],
                        request_function: AwbcFunctionId(1),
                        item_binding: AwbcRegisterId(target.item_binding.get().get()),
                        limit: 3,
                    },
                        },
            ),
        }],
        flow_bindings: vec![test_flow_binding()],
        flow_executables: vec![test_flow_executable()],
        entries: vec![crate::awbc::schema::AwbcEntry {
            runtime_id: crate::plan::EntryRuntimeId::canonical("main")
                .expect("test entry runtime ID is valid"),
            binding: crate::entry::EntryBindingIdentity::from_bytes([1; 32]),
            public_id: AwbcStringId(0),
            kind: crate::awbc::schema::AwbcEntryKind::Cli,
            target: crate::awbc::schema::AwbcEntryTarget::Function {
                function: AwbcFunctionId(0),
            },
            roles: crate::entry::RuntimeEntryRoles::None,
        }],
        ..AwbcProgram::default()
    };
    program.task_plans.push(AwbcTaskPlan {
        class: AwbcTaskClass::Io,
        priority: 0,
        cancel_scope: AwbcStringId(3),
        policy: AwbcTaskPolicy::JoinSameKey,
        handle_type: crate::task::TaskHandleType::Need {
            payload: if output == AwaitManyFixtureOutput::Result {
                AwbcTypeId(6)
            } else {
                item_ty
            },
        },
        execution: crate::awbc::schema::AwbcTaskPlanExecution::Host(
            crate::awbc::schema::AwbcHostTaskPlan {
                signature: AwbcSignatureId(1),
                request: AwbcTaskRequestProjection::SourceTemplate {
                    capability: child_capability,
                },
                arguments: vec![AwbcHostArgument {
                    name: None,
                    spread: false,
                }],
                kind: AwbcHostTaskPlanKind::Template {
                    family: crate::task::NeedProducerFamily::AwaitManyChild,
                    contract: target.child.definition.contract,
                    site: target.child.definition.producer_site,
                    plan: original
                        .task_plan(&target.child.definition.plan)
                        .unwrap()
                        .key(),
                    request_function: AwbcFunctionId(2),
                },
            },
        ),
    });
    if output == AwaitManyFixtureOutput::Result {
        program.strings.extend(["Ok".to_owned(), "Err".to_owned()]);
        let result = |ok| AwbcRuntimeTypeShape::Variant {
            owner: crate::awbc::schema::AwbcVariantIdentity::Builtin(
                crate::pattern::RuntimeBuiltinVariantIdentity::Result,
            ),
            arguments: vec![],
            cases: vec![
                crate::awbc::schema::AwbcVariantCase {
                    name: AwbcStringId(4),
                    payload: Some(ok),
                },
                crate::awbc::schema::AwbcVariantCase {
                    name: AwbcStringId(5),
                    payload: Some(AwbcTypeId(4)),
                },
            ],
        };
        program.runtime_types.extend([
            AwbcRuntimeType::new(
                RuntimeSemanticTypeId::from_bytes([0xb2; 32]),
                AwbcRuntimeTypeShape::Tuple(vec![sequence_ty]),
            ),
            AwbcRuntimeType::new(
                RuntimeSemanticTypeId::from_bytes([0xb0; 32]),
                result(AwbcTypeId(4)),
            ),
            AwbcRuntimeType::new(
                RuntimeSemanticTypeId::from_bytes([0xb1; 32]),
                result(AwbcTypeId(5)),
            ),
        ]);
        program.frame_layouts[0].slots.push(AwbcFrameSlot {
            name: None,
            ty: AwbcTypeId(7),
            role: AwbcFrameSlotRole::ReturnValue,
            scope_depth: 0,
        });
        program.patterns.push(AwbcPattern::Bind {
            target: AwbcRegisterId(1),
            mutable: false,
            expected: Some(AwbcTypeId(7)),
        });
        let AwbcTerminator::AwaitMany { binding, .. } = &mut program.blocks[0].terminator else {
            unreachable!()
        };
        *binding = Some(AwbcPatternId(0));
    }
    program.instructions = vec![
        AwbcInstruction::MakeTuple {
            dst: AwbcRegisterId(0),
            items: vec![],
        },
        AwbcInstruction::MakeTuple {
            dst: AwbcRegisterId(1),
            items: vec![AwbcRegisterId(0)],
        },
    ];
    for (declaration, function, signature, inputs, tuple_ty, result_register, instruction) in [
        (
            "request.base",
            1,
            3,
            vec![],
            AwbcTypeId(3),
            AwbcRegisterId(0),
            0,
        ),
        (
            "request.child",
            2,
            4,
            vec![item_ty],
            AwbcTypeId(4),
            AwbcRegisterId(1),
            1,
        ),
    ] {
        let mut slots: Vec<_> = inputs
            .iter()
            .map(|ty| AwbcFrameSlot {
                name: None,
                ty: *ty,
                role: AwbcFrameSlotRole::Parameter,
                scope_depth: 0,
            })
            .collect();
        slots.push(AwbcFrameSlot {
            name: None,
            ty: tuple_ty,
            role: AwbcFrameSlotRole::ReturnValue,
            scope_depth: 0,
        });
        program.frame_layouts.push(AwbcFrameLayout {
            scopes: vec![],
            slots,
            max_scope_depth: 0,
        });
        let block = AwbcBlockId(program.blocks.len() as u32);
        program.blocks.push(AwbcBlock {
            owner: AwbcFunctionId(function),
            instructions: AwbcTableRange::new(instruction, 1),
            terminator: AwbcTerminator::Return {
                value: Some(result_register),
            },
            safe_point: AwbcSafePointKind::CallableBoundary,
            source_map: None,
        });
        program.functions.push(AwbcFunction {
            definition: crate::plan::RuntimeFunctionDefinitionIdentity::from_accepted_identity(*blake3::hash(format!("arcweft.core.product_step.await_many_product_program.{declaration}.v1\0").as_bytes()).as_bytes()),
            semantic_role: crate::plan::RuntimeFunctionSemanticRole::Ordinary,
            public_id: None,
            kind: AwbcFunctionKind::Ordinary,
            signature: AwbcSignatureId(signature),
            type_context: None,
            input_ownership: (0..inputs.len())
                .map(|position| {
                    AwbcFunctionInputOwnership::capture(
                manual_awbc_capture_origin(&format!("arcweft-core.src.awbc.product_step.tests.await_many_product_program.input-b[{position}]")),
                        u32::try_from(position).expect("fixture input ordinal"),
                        crate::plan::RuntimeFunctionCaptureMode::Move,
                    )
                })
                .collect(),
            frame_layout: AwbcFrameLayoutId(function),
            blocks: AwbcTableRange::new(block.0, 1),
            entry_block: block,
            flags: AwbcFunctionFlags::empty().with(AwbcFunctionFlag::Deterministic),
        });
    }
    program.original_source = Some(
        original
            .task_source_artifact(crate::plan::RuntimeTaskSourceArtifactLimits::default())
            .unwrap(),
    );
    program.functions[0].semantic_role = crate::plan::RuntimeFunctionSemanticRole::Flow;
    for (index, producer) in [&target.base, &target.child].into_iter().enumerate() {
        let function = &mut program.functions[index + 1];
        function.definition = producer
            .definition
            .function
            .generated_child(crate::plan::RuntimeGeneratedFunctionRole::TaskRequest);
        function.input_ownership = if index == 0 {
            vec![]
        } else {
            vec![AwbcFunctionInputOwnership::capture(
                original
                    .local_declarations()
                    .get(target.item_binding)
                    .unwrap()
                    .origin(),
                0,
                crate::plan::RuntimeFunctionCaptureMode::Copy,
            )]
        };
    }
    if let Some((producer, captures)) = thread {
        let root_definition = program.functions[0].definition;
        let root_inputs = program.functions[0].input_ownership.clone();
        program.functions[0].definition = producer
            .function
            .generated_child(crate::plan::RuntimeGeneratedFunctionRole::TaskBody);
        program.functions[0].semantic_role = crate::plan::RuntimeFunctionSemanticRole::Ordinary;
        program.functions[0].kind = AwbcFunctionKind::ProgramTask;
        program.blocks[0].safe_point = AwbcSafePointKind::CallableBoundary;
        program.functions[0].flags = program.functions[0]
            .flags
            .with(AwbcFunctionFlag::MayAllocate);
        program.functions[0].public_id = None;
        program.functions[0].input_ownership = vec![AwbcFunctionInputOwnership::owned(
            original
                .local_declarations()
                .get(captures[0].local)
                .unwrap()
                .origin(),
            crate::plan::RuntimeFunctionInputSource::Capture { position: 0 },
            crate::plan::RuntimeFunctionInputTransfer::ExternalBinding,
        )];
        program.signatures[0].result = Some(AwbcTypeId(7));
        program.blocks[1].terminator = AwbcTerminator::Return {
            value: Some(AwbcRegisterId(1)),
        };
        program.runtime_types.push(AwbcRuntimeType::new(
            RuntimeSemanticTypeId::from_bytes([0xb3; 32]),
            AwbcRuntimeTypeShape::Task(AwbcTypeId(7)),
        ));
        program.task_plans.push(AwbcTaskPlan {
            class: AwbcTaskClass::Cpu,
            priority: producer.priority.0,
            cancel_scope: AwbcStringId(3),
            policy: AwbcTaskPolicy::AlwaysStart,
            handle_type: producer.handle_type.map_payload(|_| AwbcTypeId(7)),
            execution: crate::awbc::schema::AwbcTaskPlanExecution::Program(
                crate::awbc::schema::AwbcProgramTaskPlan {
                    body: crate::awbc::schema::AwbcProgramTaskKernel::Flow,
                    delivery: crate::task::ProgramTaskDelivery::HostMetadata,
                    source: original.task_plan(&producer.plan).unwrap().key().into(),
                    kernel: AwbcFunctionId(0),
                    capture_modes: vec![crate::value::RuntimeLocalReadMode::Copy],
                },
            ),
        });
        program.signatures.push(AwbcSignature {
            params: vec![sequence_ty],
            result: None,
            effects: AwbcEffectSetId(0),
        });
        program.frame_layouts.push(AwbcFrameLayout {
            scopes: vec![],
            slots: [sequence_ty, AwbcTypeId(8), AwbcTypeId(7)]
                .into_iter()
                .enumerate()
                .map(|(index, ty)| AwbcFrameSlot {
                    name: None,
                    ty,
                    role: if index == 0 {
                        AwbcFrameSlotRole::Parameter
                    } else {
                        AwbcFrameSlotRole::Temporary
                    },
                    scope_depth: 0,
                })
                .collect(),
            max_scope_depth: 0,
        });
        program.instructions.push(AwbcInstruction::StartProgram {
            dst: AwbcRegisterId(1),
            plan: crate::awbc::schema::AwbcTaskPlanId(2),
            args: vec![AwbcRegisterId(0)],
        });
        program.patterns.push(AwbcPattern::Bind {
            target: AwbcRegisterId(2),
            mutable: false,
            expected: Some(AwbcTypeId(7)),
        });
        program.resume_points.push(AwbcResumePoint {
            function: AwbcFunctionId(3),
            block: AwbcBlockId(5),
            frame_layout: AwbcFrameLayoutId(3),
            kind: AwbcSafePointKind::Await,
        });
        program.blocks.extend([
            AwbcBlock {
                owner: AwbcFunctionId(3),
                instructions: AwbcTableRange::new(2, 1),
                terminator: AwbcTerminator::Await {
                    handle: AwbcRegisterId(1),
                    binding: Some(AwbcPatternId(1)),
                    observer: None,
                    resume: AwbcResumePointId(1),
                },
                safe_point: AwbcSafePointKind::FlowEntry,
                source_map: None,
            },
            AwbcBlock {
                owner: AwbcFunctionId(3),
                instructions: AwbcTableRange::new(0, 0),
                terminator: AwbcTerminator::Return { value: None },
                safe_point: AwbcSafePointKind::Return,
                source_map: None,
            },
        ]);
        program.functions.push(AwbcFunction {
            definition: root_definition,
            semantic_role: crate::plan::RuntimeFunctionSemanticRole::Flow,
            public_id: Some(AwbcStringId(0)),
            kind: AwbcFunctionKind::Flow,
            signature: AwbcSignatureId(5),
            type_context: None,
            input_ownership: root_inputs,
            frame_layout: AwbcFrameLayoutId(3),
            blocks: AwbcTableRange::new(4, 2),
            entry_block: AwbcBlockId(4),
            flags: AwbcFunctionFlags::empty()
                .with(AwbcFunctionFlag::Deterministic)
                .with(AwbcFunctionFlag::MaySuspend),
        });
        program.flow_bindings[0].function = AwbcFunctionId(3);
        program.flow_executables[0].function = AwbcFunctionId(3);
        program.entries[0].target = crate::awbc::schema::AwbcEntryTarget::Function {
            function: AwbcFunctionId(3),
        };
        let spawn = AwbcStringId(program.strings.len().try_into().unwrap());
        program.strings.push("control.spawn".into());
        let effects = AwbcEffectSetId(program.effect_sets.len().try_into().unwrap());
        program
            .effect_sets
            .push(crate::awbc::schema::AwbcEffectSet {
                effects: vec![spawn],
            });
        let caller = program.functions[3].signature;
        program.signatures[caller.index()].effects = effects;
    }
    program.canonicalize_string_table();
    program
}

fn push_effect_plan(program: &mut AwbcProgram, kind: AwbcEffectKind) -> AwbcEffectPlanId {
    let static_arg_count = match kind {
        AwbcEffectKind::Audio
        | AwbcEffectKind::RegistryWrite
        | AwbcEffectKind::RegistryDrop
        | AwbcEffectKind::EmitAction => 0,
        AwbcEffectKind::Call
        | AwbcEffectKind::SignalWrite
        | AwbcEffectKind::MetricWrite
        | AwbcEffectKind::Out
        | AwbcEffectKind::Ensure
        | AwbcEffectKind::Break => 2,
        AwbcEffectKind::Log | AwbcEffectKind::Assert => 4,
        AwbcEffectKind::EmitEvent => 3,
        AwbcEffectKind::Wait
        | AwbcEffectKind::Return
        | AwbcEffectKind::Panic
        | AwbcEffectKind::Fail
        | AwbcEffectKind::Bail
        | AwbcEffectKind::Close
        | AwbcEffectKind::Select
        | AwbcEffectKind::Continue => 1,
    };
    let static_args = (0..static_arg_count)
        .map(|index| {
            if kind == AwbcEffectKind::Wait && index == 0 {
                return constant_duration(program, 5);
            }
            if kind == AwbcEffectKind::Assert && index == 0 {
                return constant_bytes(program, &[7; 16]);
            }
            if kind == AwbcEffectKind::Assert && index == 1 {
                return constant_bool(program, false);
            }
            let value = if kind == AwbcEffectKind::Assert && index == 3 {
                "always".to_owned()
            } else {
                format!("arg{index}")
            };
            constant_string(program, &value)
        })
        .collect();
    let effect = AwbcEffectPlanId(
        u32::try_from(program.effect_plans.len()).expect("test effect table index fits u32"),
    );
    let payload = match kind {
        AwbcEffectKind::Audio => {
            crate::awbc::schema::AwbcEffectPayload::Audio(AwbcAudioCommandId(0))
        }
        AwbcEffectKind::RegistryWrite => crate::awbc::schema::AwbcEffectPayload::RegistryWrite {
            key: arcweft_id::LifetimeRegistryKey::new(
                arcweft_id::LifetimeScopeKind::Flow,
                Box::new([]),
            ),
            value_type: AwbcTypeId(0),
        },
        AwbcEffectKind::RegistryDrop => crate::awbc::schema::AwbcEffectPayload::RegistryDrop {
            target: crate::effect::RuntimeRegistryDropTarget::new(
                arcweft_id::LifetimeRegistryKey::new(
                    arcweft_id::LifetimeScopeKind::Flow,
                    Box::new([]),
                ),
                crate::effect::RuntimeRegistryReadKind::Required,
                AwbcTypeId(0),
            ),
            policy: crate::effect::RuntimeDropPolicyKind::Default,
        },
        AwbcEffectKind::EmitAction => crate::awbc::schema::AwbcEffectPayload::EmitAction {
            payload_type: AwbcTypeId(0),
        },
        kind => crate::awbc::schema::AwbcEffectPayload::try_from((kind, static_args))
            .expect("constant effect kind has a static payload"),
    };
    program.effect_plans.push(AwbcEffectPlan {
        signature: AwbcSignatureId(0),
        capability: None,
        payload,
        resources: Vec::new(),
    });
    effect
}

fn effect_test_arguments_mut(
    program: &mut AwbcProgram,
    effect: AwbcEffectPlanId,
) -> &mut Vec<AwbcConstantId> {
    match &mut program.effect_plans[effect.index()].payload {
        crate::awbc::schema::AwbcEffectPayload::Assert(args) => args,
        payload => panic!("fixture expects an Assert argument role: {payload:?}"),
    }
}

fn constant_duration(program: &mut AwbcProgram, nanos: u64) -> crate::awbc::schema::AwbcConstantId {
    let id = crate::awbc::schema::AwbcConstantId(
        u32::try_from(program.constants.len()).expect("test constant index fits u32"),
    );
    program.constants.push(AwbcConstant::DurationNanos(nanos));
    id
}

fn constant_bytes(program: &mut AwbcProgram, value: &[u8]) -> crate::awbc::schema::AwbcConstantId {
    let id = crate::awbc::schema::AwbcConstantId(
        u32::try_from(program.constants.len()).expect("test constant index fits u32"),
    );
    program
        .constants
        .push(crate::awbc::schema::AwbcConstant::Bytes(value.to_vec()));
    id
}

fn constant_bool(program: &mut AwbcProgram, value: bool) -> crate::awbc::schema::AwbcConstantId {
    let id = crate::awbc::schema::AwbcConstantId(
        u32::try_from(program.constants.len()).expect("test constant index fits u32"),
    );
    program.constants.push(AwbcConstant::Bool(value));
    id
}

fn constant_string(program: &mut AwbcProgram, value: &str) -> crate::awbc::schema::AwbcConstantId {
    let string =
        AwbcStringId(u32::try_from(program.strings.len()).expect("test string index fits u32"));
    program.strings.push(value.to_owned());
    let constant = crate::awbc::schema::AwbcConstantId(
        u32::try_from(program.constants.len()).expect("test constant index fits u32"),
    );
    program.constants.push(AwbcConstant::String(string));
    constant
}

fn manual_awbc_formal_identity(declaration: &str) -> crate::plan::RuntimeFunctionParameterIdentity {
    let mut hash = blake3::Hasher::new();
    hash.update(b"arcweft.manual-awbc-formal.v1\0");
    hash.update(declaration.as_bytes());
    crate::plan::RuntimeFunctionParameterIdentity::from_accepted_identity(
        *hash.finalize().as_bytes(),
    )
}

fn manual_awbc_capture_origin(declaration: &str) -> crate::plan::RuntimeLocalOrigin {
    let mut hash = blake3::Hasher::new();
    hash.update(b"arcweft.manual-awbc-capture.v1\0");
    hash.update(declaration.as_bytes());
    crate::plan::RuntimeLocalOrigin::Binding(*hash.finalize().as_bytes())
}

#[test]
fn product_observation_visitor_includes_nested_asset_payloads_once() {
    let mut executor = AwbcProductStepExecutor::for_entry(return_program(), AwbcEntryId(0), 64)
        .expect("fixture Product starts");
    let value = RuntimeValue::Tuple(vec![fixture_bundle_image_handle()]);
    assert!(value.ownership().permits_copy());
    executor
        .facade_fiber
        .frame
        .observations
        .record_effect(&LineEffectRequest::SignalWrite(
            crate::effect::RuntimeAssignment::try_copy("signal.asset".to_owned(), &value)
                .expect("the complete asset tuple is unrestricted"),
        ));
    let mut roles = Vec::new();
    executor
        .visit_live_runtime_values(|value| {
            if let Some(role) = crate::value::runtime_bundle_asset_opaque_role(value) {
                roles.push(role);
            }
            Ok::<(), std::convert::Infallible>(())
        })
        .expect("the Product visitor includes retained observations");
    assert_eq!(
        roles,
        vec![crate::value::RuntimeBundleAssetOpaqueRole::ImageHandle]
    );
}

#[test]
fn product_observation_inert_rollback_retains_typed_signal_and_metric_values() {
    let mut executor = AwbcProductStepExecutor::for_entry(return_program(), AwbcEntryId(0), 64)
        .expect("fixture Product starts");
    let value = RuntimeValue::Tuple(vec![
        RuntimeValue::String("true".to_owned()),
        fixture_bundle_image_handle(),
    ]);
    executor
        .facade_fiber
        .frame
        .observations
        .record_effect(&LineEffectRequest::SignalWrite(
            crate::effect::RuntimeAssignment::try_copy("signal.asset".to_owned(), &value)
                .expect("the complete retained tuple is unrestricted"),
        ));
    executor
        .facade_fiber
        .frame
        .observations
        .record_effect(&LineEffectRequest::MetricWrite(
            crate::effect::RuntimeAssignment::try_new(
                "metric.count".to_owned(),
                RuntimeValue::u64(u64::MAX),
            )
            .expect("the unsigned metric is unrestricted"),
        ));
    let image = executor
        .inert_rollback_image()
        .expect("complete inert Product image");
    let wire =
        AwbcProductExecutorSaveSnapshot::from_live(&image, executor.admitted_program()).unwrap();
    let bytes = serde_json::to_vec(&wire).expect("observation save is inert JSON");
    let saved: AwbcProductExecutorSaveSnapshot =
        serde_json::from_slice(&bytes).expect("typed Product save decodes without live values");
    let executor = executor
        .restore_inert_snapshot_owned(saved)
        .expect("the exact Product restores");
    assert_eq!(
        executor.fiber().frame.observations.signals()["signal.asset"].value(),
        &value
    );
    assert_eq!(
        executor.fiber().frame.observations.metrics()["metric.count"].value(),
        &RuntimeValue::u64(u64::MAX),
    );
    let mut roles = Vec::new();
    executor
        .visit_live_runtime_values(|value| {
            if let Some(role) = crate::value::runtime_bundle_asset_opaque_role(value) {
                roles.push(role);
            }
            Ok::<(), std::convert::Infallible>(())
        })
        .expect("the restored graph remains fully visible");
    assert_eq!(
        roles,
        vec![crate::value::RuntimeBundleAssetOpaqueRole::ImageHandle]
    );
}

#[test]
fn blocked_defer_front_keeps_running_tail_and_host_resume_within_the_caller_budget() {
    let mut program = defer_host_call_program();
    program.frame_layouts[1].slots.push(AwbcFrameSlot {
        name: None,
        ty: AwbcTypeId(0),
        role: AwbcFrameSlotRole::Temporary,
        scope_depth: 0,
    });
    program.instructions.extend([
        AwbcInstruction::LoadConst {
            dst: AwbcRegisterId(3),
            constant: AwbcConstantId(3),
        },
        AwbcInstruction::CommitDialogueResult {
            source: AwbcRegisterId(3),
        },
    ]);
    program.blocks[1].instructions.len += 2;
    for block in &mut program.blocks[2..4] {
        block.instructions.start += 2;
    }
    let tail =
        AwbcFunctionId(u32::try_from(program.functions.len()).expect("tail function ordinal"));
    let tail_block = AwbcBlockId(u32::try_from(program.blocks.len()).expect("tail block ordinal"));
    let spawn = u32::try_from(program.instructions.len()).expect("spawn instruction ordinal");
    program.instructions.push(AwbcInstruction::Nop);

    program.functions.push(AwbcFunction {
        definition: crate::plan::RuntimeFunctionDefinitionIdentity::from_accepted_identity(
            *blake3::hash(b"g06.blocked-defer-running-tail.v1\0").as_bytes(),
        ),
        semantic_role: crate::plan::RuntimeFunctionSemanticRole::Ordinary,
        public_id: None,
        kind: AwbcFunctionKind::Ordinary,
        signature: AwbcSignatureId(0),
        type_context: None,
        input_ownership: Vec::new(),
        frame_layout: AwbcFrameLayoutId(0),
        blocks: AwbcTableRange::new(tail_block.0, 1),
        entry_block: tail_block,
        flags: AwbcFunctionFlags::default(),
    });
    program.blocks.push(AwbcBlock {
        owner: tail,
        instructions: AwbcTableRange::new(spawn, 1),
        terminator: AwbcTerminator::Return { value: None },
        safe_point: AwbcSafePointKind::CallableBoundary,
        source_map: None,
    });
    program
        .verify(Default::default(), Default::default())
        .expect("mixed owned queue verifies");
    let bytes = program
        .encode_canonical()
        .expect("mixed queue canonical program");
    let program =
        AwbcProgram::decode_canonical(&bytes, crate::awbc::codec::AwbcDecodeBudget::default())
            .expect("the actual queue program decodes");
    let (mut executor, activation, mut backend) = registered_root_defer_executor(program);
    let mut transaction = executor.dialogues.begin_transaction(&activation).unwrap();
    for _ in 0..2 {
        executor
            .step_dialogue_activation(&mut transaction, &mut backend)
            .unwrap();
    }
    assert!(matches!(
        transaction.line().result(),
        crate::line_task::RuntimeDialogueResultState::Committed {
            ty: AwbcTypeId(0),
            value: RuntimeValue::Unit
        }
    ));
    commit_test_dialogue_transaction(&mut executor, transaction);
    let (prepared, inflight) = prepare_root_defer_child(&mut executor, &activation);
    assert!(prepared);
    assert_eq!(inflight.map(|(_, site)| site.index()), Some(2));

    let mut issued = crate::step::RuntimeStepOutput::default();
    assert!(executor.step_next_child(
        &mut issued,
        &mut backend,
        &mut RuntimeStepInput::default(),
        &mut Vec::new(),
    ));
    let [request] = issued.requests.host_calls.as_slice() else {
        panic!("the actual deferred child issues one host request");
    };
    let request_id = request.id.clone();
    assert_eq!(
        request.args(),
        [RuntimePayload(RuntimeValue::String("last".to_owned()))]
    );
    assert_eq!(executor.child_fibers.len(), 1);
    assert!(!executor.child_fibers[0].has_internal_work());

    let one_op = RuntimeStepOptions {
        mode: crate::step::RuntimeStepMode::OneOp,
        budget: crate::step::RuntimeStepBudget { max_ops: 1 },
        ..RuntimeStepOptions::default()
    };
    let spawned = executor.step(RuntimeStepInput::default(), one_op);
    assert_eq!(spawned.stats.executed_ops, 1);
    let instance = crate::runtime_id::RuntimeFiberInstanceId::from_allocated(
        executor
            .next_fiber_instance
            .take_next(crate::runtime_id::RuntimeIdNamespace::FiberInstance)
            .unwrap(),
    );
    let fiber = FiberState::for_function_in_context(
        &executor.program,
        crate::awbc::fiber::AwbcFiberRoot::Function(tail),
        tail,
        crate::awbc::fiber::FiberCreationContext::new(
            instance,
            executor.next_generation,
            executor.fiber.budget.quantum,
            executor.fiber.presentation_bank(),
        ),
    )
    .unwrap();
    executor.next_generation += 1;
    executor.child_fibers.push_back(super::ProductChildFiber {
        owner: super::ProductChildFiberOwner::Independent,
        fiber,
        runtime_generation: executor.runtime_generation,
        pending_host_call: None,
        pending_line_operation: None,
    });
    assert_eq!(executor.child_fibers.len(), 2);
    assert_eq!(executor.child_fibers[1].fiber.cursor.function, tail);
    let returned = executor.step(RuntimeStepInput::default(), one_op);
    assert_eq!(returned.stats.executed_ops, 1);
    assert_eq!(executor.fiber.status, FiberStatus::Suspended);
    assert_eq!(executor.fiber.dialogue_receiver(), Some(activation));
    assert!(executor.has_internal_work());

    let live = product_snapshot(&executor);
    let save = AwbcProductExecutorSaveSnapshot::from_live(&live, executor.admitted_program())
        .expect("paired queue saves");
    let encoded = serde_json::to_string(&save).expect("version-one inert queue serializes");
    let decoded: AwbcProductExecutorSaveSnapshot =
        serde_json::from_str(&encoded).expect("version-one inert queue decodes");
    assert_eq!(decoded, save);
    let restored_snapshot = decoded
        .into_live_for_program(executor.admitted_program())
        .expect("same-owner queue restores");
    let mut restored =
        AwbcProductStepExecutor::for_entry_arc(executor.program_arc(), AwbcEntryId(0), 64)
            .expect("restore destination starts");
    restored = restored
        .restore_snapshot_owned(restored_snapshot)
        .expect("exact paired owners install");
    let blocked_child = product_snapshot(&executor).child_fibers.remove(0);
    let drain = RuntimeStepOptions {
        mode: crate::step::RuntimeStepMode::Drain,
        budget: crate::step::RuntimeStepBudget { max_ops: 64 },
        ..RuntimeStepOptions::default()
    };

    let runnable = executor.step(RuntimeStepInput::default(), drain);
    let replay = restored.step(RuntimeStepInput::default(), drain);
    assert_eq!(runnable, replay);
    assert_eq!(
        runnable.stats.executed_ops, 1,
        "only the tail Return instruction is charged"
    );
    assert_eq!(runnable.stop_reason, RuntimeStepStopReason::Blocked);
    assert!(runnable.output.requests.host_calls.is_empty());
    assert_eq!(executor.child_fibers.len(), 1);
    assert_eq!(
        product_snapshot(&executor).child_fibers,
        [blocked_child.clone()]
    );
    assert!(!executor.has_internal_work());

    let blocked = executor.step(RuntimeStepInput::default(), drain);
    let blocked_replay = restored.step(RuntimeStepInput::default(), drain);
    assert_eq!(blocked, blocked_replay);
    assert_eq!(
        blocked.stats.executed_ops, 0,
        "one bounded blocked pass issues no instruction"
    );
    assert_eq!(blocked.stop_reason, RuntimeStepStopReason::Blocked);
    assert!(blocked.output.requests.host_calls.is_empty());
    assert_eq!(product_snapshot(&executor).child_fibers, [blocked_child]);

    let resume = || RuntimeStepInput {
        host_call_results: vec![RuntimeHostCallResult {
            id: request_id.clone(),
            outcome: Ok(RuntimePayload(RuntimeValue::Unit)),
        }],
        ..RuntimeStepInput::default()
    };
    let completed = executor.step(resume(), drain);
    let completed_replay = restored.step(resume(), drain);
    assert_eq!(completed, completed_replay);
    assert!(completed.stats.executed_ops > 0 && completed.stats.executed_ops <= 64);
    assert_eq!(
        completed.stop_reason,
        RuntimeStepStopReason::Blocked,
        "{completed:?}"
    );
    assert!(completed.output.diagnostics.is_empty());
    assert!(completed.output.requests.host_calls.is_empty());
    assert!(executor.child_fibers.is_empty());
    let transaction = executor
        .dialogues
        .begin_transaction(&activation)
        .expect("owned completion");
    assert_eq!(transaction.line().deferred_inflight(), None);
    executor
        .dialogues
        .restore_transaction(transaction)
        .expect("inspection restores the owner");
    let waiting = executor.step(RuntimeStepInput::default(), drain);
    let waiting_replay = restored.step(RuntimeStepInput::default(), drain);
    assert_eq!(waiting, waiting_replay);
    assert_eq!(waiting.stats.executed_ops, 0);
    assert_eq!(
        waiting.stop_reason,
        RuntimeStepStopReason::Blocked,
        "{waiting:?}"
    );
    assert!(waiting.output.flow_events.is_empty());
    assert_eq!(executor.fiber.dialogue_receiver(), Some(activation));
    let advance = || RuntimeStepInput {
        dialogue_advances: vec![activation],
        ..Default::default()
    };
    let closing = executor.step(advance(), drain);
    let closing_replay = restored.step(advance(), drain);
    assert_eq!(closing, closing_replay);
    assert!(closing.stats.executed_ops > 0 && closing.stats.executed_ops <= 64);
    assert_eq!(
        closing.stop_reason,
        RuntimeStepStopReason::Output,
        "{closing:?}"
    );
    assert!(closing.output.diagnostics.is_empty());
    let [first] = closing.output.requests.host_calls.as_slice() else {
        panic!(
            "advance runs the remaining Always defer before delivering the actual result: {closing:?}"
        );
    };
    assert_eq!(
        first.args(),
        [RuntimePayload(RuntimeValue::String("first".into()))]
    );
    assert_ne!(first.id, request_id);
    assert_eq!(executor.child_fibers.len(), 1);
    let first_id = first.id.clone();
    let finish_first = || RuntimeStepInput {
        host_call_results: vec![RuntimeHostCallResult {
            id: first_id.clone(),
            outcome: Ok(RuntimePayload(RuntimeValue::Unit)),
        }],
        ..Default::default()
    };
    let finished = executor.step(finish_first(), drain);
    let finished_replay = restored.step(finish_first(), drain);
    assert_eq!(finished, finished_replay);
    assert!(finished.stats.executed_ops > 0 && finished.stats.executed_ops <= 64);
    assert_eq!(
        finished.stop_reason,
        RuntimeStepStopReason::Done,
        "{finished:?}"
    );
    assert!(finished.output.diagnostics.is_empty());
    assert!(finished.output.requests.host_calls.is_empty());
    assert!(executor.child_fibers.is_empty());
    assert!(executor.dialogues.active_activation().is_none());
    assert_eq!(executor.fiber.status, FiberStatus::Returned);
}
