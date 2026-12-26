use std::sync::Arc;

use arcweft_id::{DeclarationName, LifetimeScopeKind};

use super::*;
use crate::awbc::schema::{AwbcProgram, AwbcRuntimeType, AwbcRuntimeTypeShape, AwbcTypeId};
use crate::entry::{RuntimeSchemaError, RuntimeSchemaLimits};
use crate::plan::{RuntimePlanBuilder, RuntimePlanTypeProjection, RuntimePlanTypeSeed};

mod journal;

fn semantic(index: u8) -> RuntimeSemanticTypeId {
    RuntimeSemanticTypeId::from_bytes([index; 32])
}

fn owners() -> [RuntimeProgramOwner; 2] {
    let mut builder = RuntimePlanBuilder::new();
    builder
        .admit_type_batch(
            [
                RuntimePlanTypeSeed::new(semantic(1), RuntimePlanTypeProjection::Bool),
                RuntimePlanTypeSeed::new(semantic(2), RuntimePlanTypeProjection::String),
                RuntimePlanTypeSeed::new(
                    semantic(3),
                    RuntimePlanTypeProjection::Tuple(Box::new([semantic(1), semantic(2)])),
                ),
            ],
            [],
        )
        .unwrap();
    let awbc = AwbcProgram {
        runtime_types: vec![
            AwbcRuntimeType::new(semantic(1), AwbcRuntimeTypeShape::Bool),
            AwbcRuntimeType::new(semantic(2), AwbcRuntimeTypeShape::String),
            AwbcRuntimeType::new(
                semantic(3),
                AwbcRuntimeTypeShape::Tuple(vec![AwbcTypeId(0), AwbcTypeId(1)]),
            ),
        ],
        ..AwbcProgram::default()
    };
    [
        RuntimeProgramOwner::Plan(Arc::new(builder.finish().unwrap())),
        RuntimeProgramOwner::Awbc(Arc::new(awbc)),
    ]
}

fn key(scope: &str, segments: &[&str]) -> LifetimeRegistryKey {
    LifetimeRegistryKey::new(
        LifetimeScopeKind::parse(scope).unwrap(),
        segments
            .iter()
            .map(|segment| DeclarationName::try_new(*segment).unwrap())
            .collect(),
    )
}

fn admission(owner: &RuntimeProgramOwner) -> RuntimeRetainedValueAdmission {
    RuntimeRetainedValueAdmission::for_program(owner.clone(), RuntimeSchemaLimits::engine_default())
}

#[test]
fn registry_update_replays_typed_data_under_both_original_executables() {
    let value = RuntimeValue::Tuple(vec![
        RuntimeValue::Bool(true),
        RuntimeValue::String("既読\0🙂".to_owned()),
    ]);
    for owner in owners() {
        for scope in [
            "frame",
            "tick",
            "cue",
            "line",
            "scene",
            "flow",
            "session",
            "global",
            "persistent",
            "章",
        ] {
            for key in [key(scope, &[]), key(scope, &["旗", "既読"])] {
                let packet = RuntimeRegistryStateUpdate::try_copy(
                    &key,
                    semantic(3),
                    None,
                    &value,
                    &mut admission(&owner),
                )
                .unwrap();
                assert_eq!(packet.key(), &key);
                assert_eq!(packet.value_type(), semantic(3));
                assert_eq!(packet.required_effect(), EffectId::state_write(&key));
                assert_eq!(packet.materialize(&mut admission(&owner)).unwrap(), value);
                // Replay data neither consumes nor mutates the original packet.
                assert_eq!(packet.materialize(&mut admission(&owner)).unwrap(), value);
            }
        }
    }
}

#[test]
fn registry_drop_checks_item_type_and_rejects_a_replaced_row() {
    let [plan, _] = owners();
    let owner = RuntimeRegistryOwner::NativeFlow;
    let source = RuntimeRegistryWriteSource::Native;
    let target = key("flow", &["flags", "target"]);
    let sibling = key("flow", &["flags", "sibling"]);
    let missing = key("flow", &["flags", "missing"]);
    let mut rows = RuntimeScopeRegistry::default();

    let put = |rows: &mut RuntimeScopeRegistry, key: &LifetimeRegistryKey, value: bool| {
        rows.prepare_write(owner, key, semantic(1), None, source, &mut admission(&plan))
            .unwrap()
            .capture(&RuntimeValue::Bool(value))
            .unwrap()
            .commit(rows)
            .unwrap();
    };
    put(&mut rows, &target, true);
    put(&mut rows, &sibling, true);
    let prepare = |rows: &RuntimeScopeRegistry, key, kind, ty| {
        rows.prepare_drop(owner, key, kind, ty, None, &mut admission(&plan))
    };
    let required = RuntimeRegistryReadKind::Required;
    let optional = RuntimeRegistryReadKind::Optional;
    assert!(prepare(&rows, &target, required, semantic(2)).is_err());
    assert!(matches!(
        prepare(&rows, &missing, required, semantic(1)),
        Err(AwbcRuntimeValueSnapshotError::Registry(
            RuntimeRegistryError::MissingValue
        ))
    ));
    prepare(&rows, &missing, optional, semantic(1))
        .unwrap()
        .commit(&mut rows)
        .unwrap();

    let stale = prepare(&rows, &target, required, semantic(1)).unwrap();
    put(&mut rows, &target, false);
    assert!(matches!(
        stale.commit(&mut rows),
        Err(AwbcRuntimeValueSnapshotError::Registry(
            RuntimeRegistryError::RowChanged
        ))
    ));
    let read = |rows: &RuntimeScopeRegistry, key| {
        rows.read(
            owner,
            key,
            required,
            semantic(1),
            None,
            &mut admission(&plan),
        )
    };
    assert_eq!(read(&rows, &target).unwrap(), RuntimeValue::Bool(false));
    prepare(&rows, &target, required, semantic(1))
        .unwrap()
        .commit(&mut rows)
        .unwrap();
    assert_eq!(
        read(&rows, &target),
        Err(RuntimeRegistryError::MissingValue.into())
    );
    assert_eq!(read(&rows, &sibling).unwrap(), RuntimeValue::Bool(true));
}

#[test]
fn prepared_registry_write_tracks_its_row_across_sibling_changes() {
    let [plan, _] = owners();
    let owner = RuntimeRegistryOwner::NativeFlow;
    let origin = RuntimeRegistryWriteSource::Native;
    let first = key("flow", &["a"]);
    let target = key("flow", &["target"]);
    let last = key("flow", &["z"]);
    let stage = |rows: &RuntimeScopeRegistry, key: &LifetimeRegistryKey, value| {
        rows.prepare_write(owner, key, semantic(1), None, origin, &mut admission(&plan))
            .unwrap()
            .capture(&RuntimeValue::Bool(value))
            .unwrap()
    };
    let read = |rows: &RuntimeScopeRegistry, key| {
        rows.read(
            owner,
            key,
            RuntimeRegistryReadKind::Required,
            semantic(1),
            None,
            &mut admission(&plan),
        )
    };
    let mut rows = RuntimeScopeRegistry::default();
    stage(&rows, &first, true).commit(&mut rows).unwrap();
    stage(&rows, &target, true).commit(&mut rows).unwrap();

    let update = stage(&rows, &target, false);
    rows.prepare_drop(
        owner,
        &first,
        RuntimeRegistryReadKind::Required,
        semantic(1),
        None,
        &mut admission(&plan),
    )
    .unwrap()
    .commit(&mut rows)
    .unwrap();
    stage(&rows, &last, true).commit(&mut rows).unwrap();
    update.commit(&mut rows).unwrap();
    assert_eq!(read(&rows, &target).unwrap(), RuntimeValue::Bool(false));
    assert_eq!(read(&rows, &last).unwrap(), RuntimeValue::Bool(true));

    let stale = stage(&rows, &target, true);
    stale.reserve(&mut rows).unwrap();
    stage(&rows, &target, false).commit(&mut rows).unwrap();
    assert!(matches!(
        stale.commit(&mut rows),
        Err(AwbcRuntimeValueSnapshotError::Registry(
            RuntimeRegistryError::RowChanged
        ))
    ));
    assert_eq!(read(&rows, &target).unwrap(), RuntimeValue::Bool(false));
    assert_eq!(read(&rows, &last).unwrap(), RuntimeValue::Bool(true));
}

#[test]
fn prepared_registry_mutations_require_the_same_live_table() {
    let [plan, _] = owners();
    let owner = RuntimeRegistryOwner::NativeFlow;
    let target = key("flow", &["target"]);
    let write = |rows: &RuntimeScopeRegistry| {
        rows.prepare_write(
            owner,
            &target,
            semantic(1),
            None,
            RuntimeRegistryWriteSource::Native,
            &mut admission(&plan),
        )
        .unwrap()
        .capture(&RuntimeValue::Bool(true))
        .unwrap()
    };
    let drop = |rows: &RuntimeScopeRegistry, kind| {
        rows.prepare_drop(
            owner,
            &target,
            kind,
            semantic(1),
            None,
            &mut admission(&plan),
        )
        .unwrap()
    };

    let mut rows = RuntimeScopeRegistry::default();
    let mut other = RuntimeScopeRegistry::default();
    let staged = write(&rows);
    assert!(matches!(
        staged.reserve(&mut other),
        Err(AwbcRuntimeValueSnapshotError::Registry(
            RuntimeRegistryError::ForeignRegistry
        ))
    ));
    assert!(matches!(
        drop(&rows, RuntimeRegistryReadKind::Optional).commit(&mut other),
        Err(AwbcRuntimeValueSnapshotError::Registry(
            RuntimeRegistryError::ForeignRegistry
        ))
    ));
    staged.commit(&mut rows).unwrap();
    assert!(other.is_empty());

    let mut inert_copy = rows.clone();
    assert_eq!(inert_copy, rows);
    let encoded = serde_json::to_value(&rows).unwrap();
    assert_eq!(encoded.as_array().unwrap().len(), 1);
    let mut restored = serde_json::from_value::<RuntimeScopeRegistry>(encoded).unwrap();
    assert_eq!(restored, rows);
    let staged = write(&rows);
    assert!(matches!(
        staged.reserve(&mut inert_copy),
        Err(AwbcRuntimeValueSnapshotError::Registry(
            RuntimeRegistryError::ForeignRegistry
        ))
    ));
    assert!(matches!(
        staged.reserve(&mut restored),
        Err(AwbcRuntimeValueSnapshotError::Registry(
            RuntimeRegistryError::ForeignRegistry
        ))
    ));
    let removal = drop(&rows, RuntimeRegistryReadKind::Required);
    assert!(matches!(
        removal.commit(&mut inert_copy),
        Err(AwbcRuntimeValueSnapshotError::Registry(
            RuntimeRegistryError::ForeignRegistry
        ))
    ));
    assert_eq!(inert_copy, rows);

    rows.clear();
    let stale_absence = write(&rows);
    rows.clear();
    assert!(matches!(
        stale_absence.commit(&mut rows),
        Err(AwbcRuntimeValueSnapshotError::Registry(
            RuntimeRegistryError::ForeignRegistry
        ))
    ));
    assert!(rows.is_empty());
}

#[test]
fn registry_update_rejects_other_programs_and_retains_the_first_failure() {
    for (owner, foreign) in owners().into_iter().zip(owners()) {
        let packet = RuntimeRegistryStateUpdate::try_copy(
            &key("flow", &["seen"]),
            semantic(1),
            None,
            &RuntimeValue::Bool(true),
            &mut admission(&owner),
        )
        .unwrap();
        let mut foreign_admission = admission(&foreign);
        let error = packet.materialize(&mut foreign_admission).unwrap_err();
        assert_eq!(
            error,
            AwbcRuntimeValueSnapshotError::ProgramOwnerMismatch {
                expected: semantic(1)
            }
        );
        assert_eq!(foreign_admission.validate(&RuntimeValue::Unit), Err(error));
        let mut standalone =
            RuntimeRetainedValueAdmission::standalone(RuntimeSchemaLimits::engine_default());
        let error = packet.materialize(&mut standalone).unwrap_err();
        assert_eq!(
            error,
            AwbcRuntimeValueSnapshotError::ProgramOwnerRequired {
                expected: semantic(1)
            }
        );
        assert_eq!(standalone.validate(&RuntimeValue::Unit), Err(error));
        assert_eq!(
            packet.materialize(&mut admission(&owner)).unwrap(),
            RuntimeValue::Bool(true)
        );
    }
}

#[test]
fn registry_update_checks_original_type_before_publishing_any_packet() {
    for owner in owners() {
        for (expected, value) in [
            (semantic(1), RuntimeValue::String("wrong type".to_owned())),
            (semantic(99), RuntimeValue::Bool(true)),
        ] {
            let mut bank = admission(&owner);
            let error = RuntimeRegistryStateUpdate::try_copy(
                &key("flow", &["seen"]),
                expected,
                None,
                &value,
                &mut bank,
            )
            .unwrap_err();
            assert!(matches!(
                error,
                AwbcRuntimeValueSnapshotError::ProgramType(_)
            ));
            assert_eq!(bank.validate(&RuntimeValue::Unit), Err(error));
        }
    }
}

#[test]
fn registry_update_cannot_copy_nested_affine_custody_into_replay_data() {
    for owner in owners() {
        let value = RuntimeValue::Tuple(vec![
            RuntimeValue::Bool(true),
            RuntimeValue::NeedHandle(crate::tests::reusable_need("registry-update")),
        ]);
        let mut bank = admission(&owner);
        let error = RuntimeRegistryStateUpdate::try_copy(
            &key("flow", &["seen"]),
            semantic(3),
            None,
            &value,
            &mut bank,
        )
        .unwrap_err();
        assert_eq!(error, AwbcRuntimeValueSnapshotError::AffineValue);
        assert_eq!(bank.validate(&RuntimeValue::Unit), Err(error));
        assert!(
            matches!(&value, RuntimeValue::Tuple(values) if matches!(values[1], RuntimeValue::NeedHandle(_)))
        );
    }
}

#[test]
fn optional_registry_read_cannot_copy_an_affine_payload() {
    use crate::value::ownership::RuntimeValueOwnershipRequirement;

    let payload = crate::pattern::RuntimeCheckedType::String.semantic_identity_digest();
    let need = semantic(4);
    let some_payload = semantic(5);
    let optional = semantic(6);
    let mut builder = RuntimePlanBuilder::new();
    builder
        .admit_type_batch(
            [
                RuntimePlanTypeSeed::new(payload, RuntimePlanTypeProjection::String),
                RuntimePlanTypeSeed::new(need, RuntimePlanTypeProjection::Need(payload)),
                RuntimePlanTypeSeed::new(
                    some_payload,
                    RuntimePlanTypeProjection::Tuple(Box::new([need])),
                ),
                RuntimePlanTypeSeed::new(
                    optional,
                    RuntimePlanTypeProjection::Option {
                        item: need,
                        some_payload,
                    },
                ),
            ],
            [],
        )
        .unwrap();
    let program = RuntimeProgramOwner::Plan(Arc::new(builder.finish().unwrap()));
    let value = RuntimeValue::NeedHandle(crate::tests::reusable_need("registry-option"));
    let value = AwbcRuntimeValueSnapshot::from_admitted_runtime_value(&value, &program).unwrap();
    admission(&program)
        .validate_option_preview(
            Some((&value).into()),
            optional,
            None,
            RuntimeValueOwnershipRequirement::Owned,
        )
        .expect("the affine payload satisfies the original Option type for an owning consumer");

    let key = key("flow", &["target"]);
    let row = RuntimeRegistryValue {
        key: key.clone(),
        expected: need,
        binding: None,
        value,
    };
    // Exercise the read boundary directly on inert row data. Restoring this
    // payload into an unrestricted Flow registry is separately forbidden.
    let rows: RuntimeScopeRegistry = serde_json::from_value(serde_json::json!([{
        "source": RuntimeRegistryWriteSource::Native,
        "row": row,
    }]))
    .unwrap();
    let mut bank = admission(&program);
    let error = rows
        .read(
            RuntimeRegistryOwner::NativeFlow,
            &key,
            RuntimeRegistryReadKind::Optional,
            optional,
            None,
            &mut bank,
        )
        .unwrap_err();
    assert_eq!(error, AwbcRuntimeValueSnapshotError::AffineValue);
    assert_eq!(bank.validate(&RuntimeValue::Unit), Err(error));
}

#[test]
fn registry_updates_share_one_value_budget_for_capture_and_replay_groups() {
    for owner in owners() {
        let limits = RuntimeSchemaLimits {
            max_nodes: 1,
            ..RuntimeSchemaLimits::engine_default()
        };
        let key = key("flow", &["seen"]);
        let mut bank = RuntimeRetainedValueAdmission::for_program(owner.clone(), limits);
        let packet = RuntimeRegistryStateUpdate::try_copy(
            &key,
            semantic(1),
            None,
            &RuntimeValue::Bool(true),
            &mut bank,
        )
        .unwrap();
        let error = RuntimeRegistryStateUpdate::try_copy(
            &key,
            semantic(1),
            None,
            &RuntimeValue::Bool(false),
            &mut bank,
        )
        .unwrap_err();
        assert_eq!(
            error,
            AwbcRuntimeValueSnapshotError::Resource(RuntimeSchemaError::BudgetExceeded {
                budget: "nodes"
            })
        );
        assert_eq!(packet.materialize(&mut bank), Err(error.clone()));
        let mut replay = RuntimeRetainedValueAdmission::for_program(owner.clone(), limits);
        assert_eq!(
            packet.materialize(&mut replay).unwrap(),
            RuntimeValue::Bool(true)
        );
        assert_eq!(packet.materialize(&mut replay), Err(error));
    }
}

#[test]
fn registry_key_metadata_is_bounded_before_value_projection() {
    for owner in owners() {
        for (limits, key, budget) in [
            (
                RuntimeSchemaLimits {
                    max_string_bytes: 4,
                    ..RuntimeSchemaLimits::engine_default()
                },
                key("flow", &["既読"]),
                "string_bytes",
            ),
            (
                RuntimeSchemaLimits {
                    max_sequence_items: 1,
                    ..RuntimeSchemaLimits::engine_default()
                },
                key("flow", &["flags", "seen"]),
                "sequence_items",
            ),
        ] {
            let mut bank = RuntimeRetainedValueAdmission::for_program(owner.clone(), limits);
            let error = RuntimeRegistryStateUpdate::try_copy(
                &key,
                semantic(1),
                None,
                &RuntimeValue::Bool(true),
                &mut bank,
            )
            .unwrap_err();
            assert_eq!(
                error,
                AwbcRuntimeValueSnapshotError::Resource(RuntimeSchemaError::BudgetExceeded {
                    budget
                })
            );
            assert_eq!(bank.validate(&RuntimeValue::Unit), Err(error));
        }
    }
}

#[test]
fn registry_update_refuses_an_unrelated_retained_invocation() {
    for owner in owners() {
        // A Bool row cannot supply a function declaration's effect binding.
        let binding =
            RuntimeFunctionEffectInstantiation::from_source_rows(semantic(1), Box::new([]));
        let mut bank = admission(&owner);
        let error = RuntimeRegistryStateUpdate::try_copy(
            &key("flow", &["seen"]),
            semantic(1),
            Some(&binding),
            &RuntimeValue::Bool(true),
            &mut bank,
        )
        .unwrap_err();
        assert!(matches!(
            error,
            AwbcRuntimeValueSnapshotError::ProgramType(_)
        ));
        assert_eq!(bank.validate(&RuntimeValue::Unit), Err(error));
    }
}

#[test]
fn registry_update_key_bounds_are_inclusive_and_precede_unknown_type_resolution() {
    for owner in owners() {
        let limits = RuntimeSchemaLimits {
            max_string_bytes: 4,
            max_sequence_items: 1,
            ..RuntimeSchemaLimits::engine_default()
        };
        let mut exact = RuntimeRetainedValueAdmission::for_program(owner.clone(), limits);
        RuntimeRegistryStateUpdate::try_copy(
            &key("flow", &["seen"]),
            semantic(1),
            None,
            &RuntimeValue::Bool(true),
            &mut exact,
        )
        .unwrap();
        let mut bank = RuntimeRetainedValueAdmission::for_program(owner, limits);
        let error = RuntimeRegistryStateUpdate::try_copy(
            &key("flow", &["flags"]),
            semantic(99),
            None,
            &RuntimeValue::Bool(true),
            &mut bank,
        )
        .unwrap_err();
        assert_eq!(
            error,
            AwbcRuntimeValueSnapshotError::Resource(RuntimeSchemaError::BudgetExceeded {
                budget: "string_bytes"
            })
        );
        assert_eq!(bank.validate(&RuntimeValue::Unit), Err(error));
    }
}

#[test]
fn registry_update_header_and_values_share_exact_encoded_byte_limits() {
    for owner in owners() {
        // Canonical length-prefixed UTF-8 names, count, 32-byte type, optional
        // binding tag, and the two-byte Bool value. Unicode counts UTF-8 bytes.
        for (key, bytes) in [
            (key("flow", &["seen"]), 46),
            (key("persistent", &[]), 47),
            (key("章", &["旗"]), 44),
        ] {
            let limits = RuntimeSchemaLimits {
                max_encoded_bytes: bytes,
                ..RuntimeSchemaLimits::engine_default()
            };
            let packet = RuntimeRegistryStateUpdate::try_copy(
                &key,
                semantic(1),
                None,
                &RuntimeValue::Bool(true),
                &mut RuntimeRetainedValueAdmission::for_program(owner.clone(), limits),
            )
            .unwrap();
            assert_eq!(
                packet
                    .materialize(&mut RuntimeRetainedValueAdmission::for_program(
                        owner.clone(),
                        limits,
                    ))
                    .unwrap(),
                RuntimeValue::Bool(true)
            );
            let short = RuntimeSchemaLimits {
                max_encoded_bytes: bytes - 1,
                ..limits
            };
            let error =
                AwbcRuntimeValueSnapshotError::Resource(RuntimeSchemaError::BudgetExceeded {
                    budget: "encoded_bytes",
                });
            let mut capture = RuntimeRetainedValueAdmission::for_program(owner.clone(), short);
            assert_eq!(
                RuntimeRegistryStateUpdate::try_copy(
                    &key,
                    semantic(1),
                    None,
                    &RuntimeValue::Bool(false),
                    &mut capture,
                )
                .unwrap_err(),
                error
            );
            assert_eq!(capture.validate(&RuntimeValue::Unit), Err(error.clone()));
            let mut replay = RuntimeRetainedValueAdmission::for_program(owner.clone(), short);
            assert_eq!(packet.materialize(&mut replay), Err(error.clone()));
            assert_eq!(replay.validate(&RuntimeValue::Unit), Err(error.clone()));

            let pair = RuntimeSchemaLimits {
                max_encoded_bytes: 2 * bytes,
                ..limits
            };
            let mut bank = RuntimeRetainedValueAdmission::for_program(owner.clone(), pair);
            for _ in 0..2 {
                RuntimeRegistryStateUpdate::try_copy(
                    &key,
                    semantic(1),
                    None,
                    &RuntimeValue::Bool(true),
                    &mut bank,
                )
                .unwrap();
            }
            assert_eq!(
                RuntimeRegistryStateUpdate::try_copy(
                    &key,
                    semantic(1),
                    None,
                    &RuntimeValue::Bool(true),
                    &mut bank,
                )
                .unwrap_err(),
                error
            );
            let mut bank = RuntimeRetainedValueAdmission::for_program(owner.clone(), pair);
            for _ in 0..2 {
                assert_eq!(
                    packet.materialize(&mut bank).unwrap(),
                    RuntimeValue::Bool(true)
                );
            }
            assert_eq!(packet.materialize(&mut bank), Err(error));
        }
    }
}

#[test]
fn registry_update_bounds_binding_header_before_its_original_type_relation() {
    let binding = RuntimeFunctionEffectInstantiation::from_source_rows(
        semantic(1),
        Box::new([std::iter::once(EffectId::parse("log.write").unwrap()).collect()]),
    );
    for owner in owners() {
        for bytes in [87, 90] {
            let limits = RuntimeSchemaLimits {
                max_encoded_bytes: bytes,
                ..RuntimeSchemaLimits::engine_default()
            };
            let mut bank = RuntimeRetainedValueAdmission::for_program(owner.clone(), limits);
            let error = RuntimeRegistryStateUpdate::try_copy(
                &key("flow", &["seen"]),
                semantic(1),
                Some(&binding),
                &RuntimeValue::Bool(true),
                &mut bank,
            )
            .unwrap_err();
            if bytes == 87 {
                assert_eq!(
                    error,
                    AwbcRuntimeValueSnapshotError::Resource(RuntimeSchemaError::BudgetExceeded {
                        budget: "encoded_bytes"
                    },)
                );
            } else {
                // All 88 header + 2 value bytes fit, but Bool is not the original
                // function declaration required by this retained invocation.
                assert!(matches!(
                    error,
                    AwbcRuntimeValueSnapshotError::ProgramType(_)
                ));
            }
            assert_eq!(bank.validate(&RuntimeValue::Unit), Err(error));
        }
    }
}
