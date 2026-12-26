use super::*;

#[test]
fn one_physical_scope_admits_restores_and_retires_both_issuing_banks_once() {
    let (program, artifact, expected, dialogue) = fixture();
    let mut banks = PresentationBanks::new(
        program.clone(),
        artifact,
        PresentationLedgerLimits::for_schema(RuntimeSchemaLimits::engine_default()),
    );
    let mut env = RuntimeEnv::default();
    let mut tokens = Vec::new();
    for (bank, value) in [(RuntimePresentationBankId::Root, true), (dialogue, false)] {
        let owner = bind(&mut banks, bank, &program, &mut env);
        tokens.push(
            banks
                .ledger_mut(bank)
                .unwrap()
                .register(&program, owner, site(), body(expected, value))
                .unwrap()
                .0,
        );
    }
    let binding = env.presentation_scope_binding().unwrap();
    assert_eq!(
        binding.banks().collect::<Vec<_>>(),
        [RuntimePresentationBankId::Root, dialogue]
    );
    assert_eq!(tokens[0].issuance(), tokens[1].issuance());
    assert_ne!(tokens[0], tokens[1]);
    env.validate_presentation_context(
        &program,
        execution(),
        fiber(),
        RuntimePresentationBankId::Root,
    )
    .unwrap();
    let mut admission = RuntimeRetainedValueAdmission::for_program(
        program.clone(),
        RuntimeSchemaLimits::engine_default(),
    );
    banks
        .admit_retained(&program, artifact, &mut admission)
        .unwrap();
    env.admit_retained(RuntimePresentationBankId::Root, &mut admission)
        .unwrap();
    admission.finish_presentation_custody().unwrap();
    let wire = binding.snapshot_admitted(&program).unwrap();
    let decoded: RuntimePresentationScopeSnapshot =
        serde_json::from_slice(&serde_json::to_vec(&wire).unwrap()).unwrap();
    assert_eq!(decoded, wire);
    let image = banks.snapshot_admitted().unwrap();
    let mut banks = image.clone().into_admitted_live(&program).unwrap();
    assert_eq!(banks.snapshot_admitted().unwrap(), image);
    let mut restored_binding = Some(decoded.into_admitted_live(&program));
    banks
        .retire_bound_scope(
            &program,
            execution(),
            fiber(),
            PresentationScopeTarget::native(
                &mut restored_binding,
                RuntimePresentationBankId::Root,
                0,
            ),
        )
        .unwrap();
    assert!(restored_binding.is_none());
    assert_eq!(
        banks
            .retirements()
            .iter()
            .map(|item| item.token.clone())
            .collect::<Vec<_>>(),
        tokens
    );
    banks
        .retire_bound_scope(
            &program,
            execution(),
            fiber(),
            PresentationScopeTarget::native(
                &mut restored_binding,
                RuntimePresentationBankId::Root,
                0,
            ),
        )
        .unwrap();
    assert_eq!(banks.retirements().len(), 2);
    let mut admission = RuntimeRetainedValueAdmission::for_program(
        program.clone(),
        RuntimeSchemaLimits::engine_default(),
    );
    banks
        .admit_retained(&program, artifact, &mut admission)
        .unwrap();
    admission.finish_presentation_custody().unwrap();
}

#[test]
fn scope_capacity_refusal_preflights_every_bank_and_keeps_both_grants_for_retry() {
    let (program, artifact, expected, dialogue) = fixture();
    let mut banks = PresentationBanks::new(
        program.clone(),
        artifact,
        PresentationLedgerLimits {
            handles: 2,
            scopes: 4,
        },
    );
    let mut prior = RuntimeEnv::default();
    let owner = bind(
        &mut banks,
        RuntimePresentationBankId::Root,
        &program,
        &mut prior,
    );
    banks
        .ledger_mut(RuntimePresentationBankId::Root)
        .unwrap()
        .register(&program, owner, site(), body(expected, false))
        .unwrap();
    banks
        .retire_bound_scope(
            &program,
            execution(),
            fiber(),
            prior
                .presentation_scope_target(crate::runtime_id::RuntimePresentationBankId::Root)
                .unwrap(),
        )
        .unwrap();
    let mut env = RuntimeEnv::default();
    let mut tokens = Vec::new();
    for (bank, value) in [(RuntimePresentationBankId::Root, true), (dialogue, false)] {
        let owner = bind(&mut banks, bank, &program, &mut env);
        tokens.push(
            banks
                .ledger_mut(bank)
                .unwrap()
                .register(&program, owner, site(), body(expected, value))
                .unwrap()
                .0,
        );
    }
    let before = banks.snapshot_admitted().unwrap();
    let grant = env
        .presentation_scope_binding()
        .unwrap()
        .snapshot_admitted(&program)
        .unwrap();
    for _ in 0..2 {
        assert_eq!(
            banks.retire_bound_scope(
                &program,
                execution(),
                fiber(),
                env.presentation_scope_target(crate::runtime_id::RuntimePresentationBankId::Root)
                    .unwrap()
            ),
            Err(RuntimePresentationError::RetirementCapacity)
        );
        assert_eq!(banks.snapshot_admitted().unwrap(), before);
        assert_eq!(
            env.presentation_scope_binding()
                .unwrap()
                .snapshot_admitted(&program)
                .unwrap(),
            grant
        );
    }
    banks.retirements_mut().clear();
    banks
        .retire_bound_scope(
            &program,
            execution(),
            fiber(),
            env.presentation_scope_target(crate::runtime_id::RuntimePresentationBankId::Root)
                .unwrap(),
        )
        .unwrap();
    assert!(env.presentation_scope_binding().is_none());
    assert_eq!(
        banks
            .retirements()
            .iter()
            .map(|item| item.token.clone())
            .collect::<Vec<_>>(),
        tokens
    );
}

#[test]
fn scope_grants_reject_duplicate_banks_at_decode_and_empty_sets_at_admission() {
    let (program, artifact, _, dialogue) = fixture();
    let mut banks: PresentationBanks<PresentationBody<RuntimePayload>> = PresentationBanks::new(
        program.clone(),
        artifact,
        PresentationLedgerLimits::for_schema(RuntimeSchemaLimits::engine_default()),
    );
    let mut env = RuntimeEnv::default();
    for bank in [RuntimePresentationBankId::Root, dialogue] {
        bind(&mut banks, bank, &program, &mut env);
    }
    let wire = env
        .presentation_scope_binding()
        .unwrap()
        .snapshot_admitted(&program)
        .unwrap();
    let value = serde_json::to_value(&wire).unwrap();
    assert_eq!(
        serde_json::from_value::<RuntimePresentationScopeSnapshot>(value.clone()).unwrap(),
        wire
    );
    for duplicate in [false, true] {
        let mut malformed = value.clone();
        let rows = malformed["grants"].as_array_mut().unwrap();
        if duplicate {
            rows.insert(0, rows[0].clone());
        } else {
            rows.reverse();
        }
        assert!(
            serde_json::from_value::<RuntimePresentationScopeSnapshot>(malformed)
                .unwrap_err()
                .is_data()
        );
    }
    let empty: RuntimePresentationScopeSnapshot =
        serde_json::from_value(serde_json::json!({"grants": []})).unwrap();
    let mut admission = RuntimeRetainedValueAdmission::for_program(
        program.clone(),
        RuntimeSchemaLimits::engine_default(),
    );
    banks
        .admit_retained(&program, artifact, &mut admission)
        .unwrap();
    let error = empty.admit_retained(&mut admission).unwrap_err();
    assert_eq!(admission.finish_presentation_custody().unwrap_err(), error);
}
