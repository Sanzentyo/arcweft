use super::*;

fn int_constant(value: i64) -> AwbcConstant {
    let mut bits = [0; 16];
    bits[..8].copy_from_slice(&value.to_le_bytes());
    AwbcConstant::Int {
        kind: AwbcSignedIntKind::I64,
        bits,
    }
}

#[test]
fn ownership_guard_executes_in_core_with_a_rejecting_vm_host_and_moves_its_input() {
    let mut program = minimal_program();
    program.strings.push("owned guard value".to_owned());
    let string = AwbcTypeId(0);
    program.runtime_types = vec![runtime_type(0x44, AwbcRuntimeTypeShape::String)];
    program.signatures[0].result = Some(string);
    program.signatures.push(AwbcSignature {
        params: vec![string],
        result: Some(string),
        effects: AwbcEffectSetId(0),
    });
    program.intrinsics = vec![AwbcIntrinsic {
        identity: crate::value::RuntimeCallTarget::Intrinsic(
            crate::value::RuntimeIntrinsic::CoreRequireUnrestricted,
        ),
        signature: AwbcSignatureId(1),
        revision: 1,
    }];
    program.frame_layouts[0].slots = (0..3)
        .map(|_| AwbcFrameSlot {
            name: None,
            ty: string,
            role: AwbcFrameSlotRole::Temporary,
            scope_depth: 0,
        })
        .collect();
    program.constants = vec![AwbcConstant::String(AwbcStringId(1))];
    program.instructions = vec![
        AwbcInstruction::LoadConst {
            dst: AwbcRegisterId(0),
            constant: AwbcConstantId(0),
        },
        AwbcInstruction::CallIntrinsic {
            dst: Some(AwbcRegisterId(1)),
            intrinsic: AwbcIntrinsicId(0),
            args: vec![AwbcRegisterId(0)],
        },
        AwbcInstruction::CallIntrinsic {
            dst: Some(AwbcRegisterId(2)),
            intrinsic: AwbcIntrinsicId(0),
            args: vec![AwbcRegisterId(1)],
        },
    ];
    program.blocks[0].instructions = AwbcTableRange::new(0, 3);
    program.blocks[0].terminator = AwbcTerminator::Return {
        value: Some(AwbcRegisterId(2)),
    };
    program.canonicalize_string_table();
    program
        .verify(AwbcVerifyBudget::default(), AwbcVerifyContext::default())
        .unwrap();
    let encoded = program.encode_canonical().unwrap();
    let decoded = AwbcProgram::decode_canonical(&encoded, Default::default()).unwrap();
    let mut fiber = FiberState::for_entry(&decoded, AwbcEntryId(0), 1, 64).unwrap();
    let options = super::super::vm::VmStepOptions {
        max_instructions: 1,
    };
    super::super::vm::step(&decoded, &mut fiber, options).unwrap();
    let RuntimeValue::String(before) = fiber
        .active_frame()
        .unwrap()
        .register(AwbcRegisterId(0))
        .unwrap()
    else {
        panic!("owned String input");
    };
    let pointer = before.as_ptr();
    // step uses RejectingVmHost, so delegating this Core check would fail.
    super::super::vm::step(&decoded, &mut fiber, options).unwrap();
    assert!(
        fiber
            .active_frame()
            .unwrap()
            .register(AwbcRegisterId(0))
            .is_err()
    );
    let RuntimeValue::String(after) = fiber
        .active_frame()
        .unwrap()
        .register(AwbcRegisterId(1))
        .unwrap()
    else {
        panic!("owned String output");
    };
    assert_eq!(after, "owned guard value");
    assert_eq!(after.as_ptr(), pointer);
}

fn mut_trait_program(receiver_out: AwbcRegisterId) -> std::sync::Arc<AwbcProgram> {
    let mut program = minimal_program();
    program.strings.push("mut_method".to_owned());
    program.canonicalize_string_table();
    let method_name = AwbcStringId(
        u32::try_from(
            program
                .strings
                .binary_search(&"mut_method".to_owned())
                .unwrap(),
        )
        .unwrap(),
    );
    let int_type = AwbcTypeId(0);
    program.runtime_types = vec![runtime_type(
        0x31,
        AwbcRuntimeTypeShape::Int(AwbcSignedIntKind::I64),
    )];
    program.signatures[0].result = Some(int_type);
    program.signatures.push(AwbcSignature {
        params: vec![int_type],
        result: Some(int_type),
        effects: AwbcEffectSetId(0),
    });
    let temp = |role| AwbcFrameSlot {
        name: None,
        ty: int_type,
        role,
        scope_depth: 0,
    };
    program.frame_layouts[0].slots = vec![
        temp(AwbcFrameSlotRole::Temporary),
        temp(AwbcFrameSlotRole::Temporary),
        temp(AwbcFrameSlotRole::Temporary),
    ];
    program.frame_layouts.push(AwbcFrameLayout {
        slots: vec![
            temp(AwbcFrameSlotRole::Parameter),
            temp(AwbcFrameSlotRole::Temporary),
        ],
        scopes: Vec::new(),
        max_scope_depth: 0,
    });
    program.constants = vec![int_constant(7), int_constant(10), int_constant(99)];
    program.instructions = vec![
        AwbcInstruction::LoadConst {
            dst: AwbcRegisterId(0),
            constant: AwbcConstantId(0),
        },
        AwbcInstruction::CallTraitMethod {
            dst: AwbcRegisterId(1),
            method: AwbcTraitMethodId(0),
            receiver: AwbcRegisterId(0),
            args: Vec::new(),
            receiver_out: Some(receiver_out),
        },
        AwbcInstruction::LoadConst {
            dst: AwbcRegisterId(1),
            constant: AwbcConstantId(1),
        },
        AwbcInstruction::Binary {
            dst: AwbcRegisterId(0),
            op: AwbcBinaryOp::Add,
            lhs: AwbcRegisterId(0),
            rhs: AwbcRegisterId(1),
        },
        AwbcInstruction::LoadConst {
            dst: AwbcRegisterId(1),
            constant: AwbcConstantId(2),
        },
    ];
    program.blocks[0].instructions = AwbcTableRange::new(0, 2);
    program.blocks[0].terminator = AwbcTerminator::Return {
        value: Some(AwbcRegisterId(1)),
    };
    program.blocks.push(AwbcBlock {
        owner: AwbcFunctionId(1),
        instructions: AwbcTableRange::new(2, 3),
        terminator: AwbcTerminator::Return {
            value: Some(AwbcRegisterId(1)),
        },
        safe_point: AwbcSafePointKind::CallableBoundary,
        source_map: None,
    });
    program.functions.push(AwbcFunction {
        definition: crate::plan::RuntimeFunctionDefinitionIdentity::from_accepted_identity(*blake3::hash(b"crates.arcweft-core.src.awbc.tests.instruction_call_execution.mut_trait_program.definition.0.v1\0").as_bytes()),
        semantic_role: crate::plan::RuntimeFunctionSemanticRole::Ordinary,
        public_id: None,
        kind: AwbcFunctionKind::TraitMethod,
        signature: AwbcSignatureId(1),
        type_context: None,
        input_ownership: vec![AwbcFunctionInputOwnership::parameter(
            manual_awbc_formal_identity(
                "arcweft-core.src.awbc.tests.instruction_call_execution.mut_trait_program.input-a",
            ),
            0,
            crate::plan::RuntimeFunctionParameterPassing::Affine,
        )],
        frame_layout: AwbcFrameLayoutId(1),
        blocks: AwbcTableRange::new(1, 1),
        entry_block: AwbcBlockId(1),
        flags: AwbcFunctionFlags::empty().with(AwbcFunctionFlag::Deterministic),
    });
    program.trait_methods.push(AwbcTraitMethod {
        public_id: method_name,
        signature: AwbcSignatureId(1),
        function: AwbcFunctionId(1),
        receiver: AwbcTraitReceiverMode::MutRef,
        receiver_state_slot: Some(AwbcRegisterId(0)),
    });
    program
        .verify(AwbcVerifyBudget::default(), AwbcVerifyContext::default())
        .unwrap();
    std::sync::Arc::new(program)
}

#[test]
fn mut_trait_return_updates_receiver_on_the_same_saved_fiber() {
    for receiver_out in [AwbcRegisterId(0), AwbcRegisterId(2)] {
        let program = mut_trait_program(receiver_out);
        let mut fiber = FiberState::for_entry(&program, AwbcEntryId(0), 1, 64).unwrap();
        for _ in 0..8 {
            if fiber.cursor.function == AwbcFunctionId(1) && fiber.cursor.instruction_offset == 2 {
                break;
            }
            let output = super::super::vm::step(
                &program,
                &mut fiber,
                super::super::vm::VmStepOptions {
                    max_instructions: 1,
                },
            )
            .unwrap();
            assert!(matches!(output.exit, super::super::vm::VmExit::Running));
        }
        assert_eq!(fiber.cursor.function, AwbcFunctionId(1));
        assert_eq!(fiber.cursor.instruction_offset, 2);
        assert_eq!(
            fiber
                .active_frame()
                .unwrap()
                .register(AwbcRegisterId(0))
                .unwrap()
                .try_i64(),
            Some(17)
        );
        fiber.budget.remaining = 0;
        assert!(matches!(
            super::super::vm::step(
                &program,
                &mut fiber,
                super::super::vm::VmStepOptions {
                    max_instructions: 1
                }
            )
            .unwrap()
            .exit,
            super::super::vm::VmExit::BudgetYield(_)
        ));
        let snapshot = AwbcFiberStateSnapshot::from_live(
            &fiber,
            &mut crate::value::RuntimeRetainedValueAdmission::for_program(
                crate::task::RuntimeProgramOwner::Awbc(std::sync::Arc::clone(&program)),
                crate::entry::RuntimeSchemaLimits::engine_default(),
            ),
        )
        .unwrap();
        let encoded = serde_json::to_vec(&snapshot).unwrap();
        let decoded: AwbcFiberStateSnapshot = serde_json::from_slice(&encoded).unwrap();
        let owner = RuntimeProgramOwner::Awbc(std::sync::Arc::clone(&program));
        let mut forged = decoded.clone();
        forged.frames[1].return_to.as_mut().unwrap().destination = Some(AwbcRegisterId(0));
        assert!(forged.into_live_for_program(&owner).is_err());
        let mut restored = decoded.into_live_for_program(&owner).unwrap();
        restored.validate_for_program(&program).unwrap();
        restored.resume_budget_yield(&program).unwrap();
        restored.replenish_budget();
        let mut cancelled = AwbcFiberStateSnapshot::from_live(
            &restored,
            &mut crate::value::RuntimeRetainedValueAdmission::for_program(
                crate::task::RuntimeProgramOwner::Awbc(std::sync::Arc::clone(&program)),
                crate::entry::RuntimeSchemaLimits::engine_default(),
            ),
        )
        .unwrap()
        .into_live_for_program(&owner)
        .unwrap();
        assert!(matches!(
            super::super::vm::cancel_fiber(&program, &mut cancelled)
                .unwrap()
                .exit,
            super::super::vm::VmExit::Cancelled
        ));
        for _ in 0..8 {
            if restored.frames.len() == 1 {
                break;
            }
            let output = super::super::vm::step(
                &program,
                &mut restored,
                super::super::vm::VmStepOptions {
                    max_instructions: 1,
                },
            )
            .unwrap();
            assert_eq!(output.exit, super::super::vm::VmExit::Running);
        }
        assert_eq!(restored.frames.len(), 1);
        if receiver_out == AwbcRegisterId(0) {
            assert_eq!(
                restored.frames[0]
                    .register(AwbcRegisterId(0))
                    .unwrap()
                    .try_i64(),
                Some(17)
            );
        } else {
            assert!(restored.frames[0].register(AwbcRegisterId(0)).is_err());
            assert_eq!(
                restored.frames[0]
                    .register(AwbcRegisterId(2))
                    .unwrap()
                    .try_i64(),
                Some(17)
            );
        }
        let output = super::super::vm::step(
            &program,
            &mut restored,
            super::super::vm::VmStepOptions {
                max_instructions: 1,
            },
        )
        .unwrap();
        assert_eq!(
            output.exit,
            super::super::vm::VmExit::Returned(Some(RuntimeValue::Int(
                crate::value::RuntimeInt::I64(99)
            )))
        );
        assert!(
            restored.frames[0]
                .registers
                .iter()
                .all(|slot| slot.is_vacant())
        );
        assert!(
            restored.frames[0].register(AwbcRegisterId(1)).is_err(),
            "the returned value was transferred to the VM exit"
        );
    }

    let mut overlapping = (*mut_trait_program(AwbcRegisterId(2))).clone();
    for register in [AwbcRegisterId(1), AwbcRegisterId(2)] {
        let AwbcInstruction::CallTraitMethod {
            dst, receiver_out, ..
        } = &mut overlapping.instructions[1]
        else {
            unreachable!("fixture call remains at instruction one")
        };
        let aliases_result = *dst == register;
        *receiver_out = Some(register);
        let result = overlapping.verify(AwbcVerifyBudget::default(), AwbcVerifyContext::default());
        if aliases_result {
            assert!(matches!(
                result,
                Err(AwbcVerifyError::InvalidInvariant { .. })
            ));
        } else {
            result.expect("distinct receiver and return destinations are admissible");
        }
    }
}

fn manual_awbc_formal_identity(declaration: &str) -> crate::plan::RuntimeFunctionParameterIdentity {
    let mut hash = blake3::Hasher::new();
    hash.update(b"arcweft.manual-awbc-formal.v1\0");
    hash.update(declaration.as_bytes());
    crate::plan::RuntimeFunctionParameterIdentity::from_accepted_identity(
        *hash.finalize().as_bytes(),
    )
}
