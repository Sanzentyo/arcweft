use super::*;
use crate::awbc::schema::AwbcVariantCase;
use crate::awbc::schema::{AwbcSignedIntKind, AwbcUnsignedIntKind};
use crate::entry::{RuntimeNominalTypeId, TypeLayoutHash};
use crate::pattern::RuntimeSemanticTypeId;
use crate::task::RuntimeProgramOwner;
use crate::value::{
    RuntimeColor, RuntimeInt, RuntimeNominalRecordValue, RuntimeRecordFieldId, RuntimeRecordValue,
    RuntimeSeq, RuntimeUInt,
};

fn program(shapes: impl IntoIterator<Item = Type>) -> AwbcProgram {
    AwbcProgram {
        runtime_types: shapes
            .into_iter()
            .enumerate()
            .map(|(index, shape)| {
                AwbcRuntimeType::new(
                    RuntimeSemanticTypeId::from_bytes([u8::try_from(index).unwrap(); 32]),
                    shape,
                )
            })
            .collect(),
        ..AwbcProgram::default()
    }
}

fn admits(
    program: &AwbcProgram,
    ty: u32,
    value: &RuntimeValue,
) -> Result<RuntimeValueDigest, AwbcValueAdmissionError> {
    program.accepts_value(AwbcTypeId(ty), value, RuntimeSchemaLimits::engine_default())
}

#[test]
fn color_values_are_admitted_only_by_the_awbc_color_type() {
    let program = program([Type::Color, Type::String]);
    let color = RuntimeValue::Color(RuntimeColor::new(12, 34, 56, 78));

    assert!(admits(&program, 0, &color).is_ok());
    assert!(admits(&program, 1, &color).is_err());
}

#[test]
fn const_identity_retains_float_bits_while_external_ingress_is_finite() {
    use arcweft_primitives::float::{FloatBits, FloatFormat};

    let program = program(FloatFormat::ALL.map(Type::Float));
    let limits = RuntimeSchemaLimits::engine_default();
    for (index, format) in FloatFormat::ALL.into_iter().enumerate() {
        let ty = AwbcTypeId(u32::try_from(index).unwrap());
        let digest = |bits: FloatBits| {
            program
                .const_value_digest(ty, &bits.into(), limits)
                .unwrap()
        };
        let negative = format.round_integer(0, true);
        let positive = format.round_integer(0, false);
        let nan = FloatBits::constant(format, "nan").unwrap();
        let payload = match nan {
            FloatBits::F16(bits) => FloatBits::F16(bits | 1),
            FloatBits::BF16(bits) => FloatBits::BF16(bits | 1),
            FloatBits::F32(bits) => FloatBits::F32(bits | 1),
            FloatBits::F64(bits) => FloatBits::F64(bits | 1),
            FloatBits::F128(bits) => FloatBits::F128(bits | 1),
        };
        assert_ne!(digest(negative), digest(positive));
        assert_ne!(digest(nan), digest(payload));
        let external = |bits: FloatBits| program.accepts_value(ty, &bits.into(), limits);
        assert_eq!(external(positive).unwrap(), external(negative).unwrap());
        assert!(matches!(
            external(nan),
            Err(AwbcValueAdmissionError::Value {
                source: RuntimeSchemaError::NonFinite { .. },
                ..
            })
        ));
        let value: RuntimeValue = payload.into();
        let mut budget = limits;
        budget.max_encoded_bytes = u64::try_from(format.bytes()).unwrap();
        assert!(program.const_value_digest(ty, &value, budget).is_err());
        budget.max_encoded_bytes += 1;
        assert_eq!(
            program.const_value_digest(ty, &value, budget).unwrap(),
            digest(payload)
        );
    }
}

#[test]
fn const_identity_includes_range_endpoints_and_inclusivity() {
    let (program, _) = range_programs();
    let digest = |last, inclusive| {
        let range = RuntimeValue::Range(RuntimeRange::Int {
            start: Some(RuntimeInt::I16(1)),
            end: Some(RuntimeInt::I16(last)),
            inclusive,
        });
        program
            .const_value_digest(AwbcTypeId(2), &range, RuntimeSchemaLimits::engine_default())
            .unwrap()
    };
    assert_ne!(digest(4, true), digest(5, true));
    assert_ne!(digest(4, true), digest(4, false));
}

#[test]
fn dense_numeric_admission_preserves_kind_width_and_snapshot_bits_for_both_owners() {
    use crate::math::{
        FloatFormat, RuntimeDenseNumericElements as Elements, RuntimeDenseNumericPayload,
        RuntimeDenseNumericType as Dense,
    };
    use crate::plan::{
        RuntimePlanBuilder, RuntimePlanTypeProjection as Projection, RuntimePlanTypeSeed,
    };
    let types = Dense::ALL;
    let program = program(types.map(Type::from));
    let mut builder = RuntimePlanBuilder::new();
    builder
        .admit_type_batch(
            types.iter().enumerate().map(|(index, ty)| {
                RuntimePlanTypeSeed::new(
                    program.runtime_types[index].semantic_identity(),
                    Projection::DenseNumeric(*ty),
                )
            }),
            [],
        )
        .unwrap();
    let plan = builder.finish().unwrap();
    let limits = RuntimeSchemaLimits::engine_default();
    for (index, ty) in types.into_iter().enumerate() {
        for finite in [true, false] {
            let elements = match ty.scalar_format() {
                FloatFormat::F16 => {
                    Elements::F16(vec![0x8000, if finite { 0x3d00 } else { 0x7e42 }])
                }
                FloatFormat::BF16 => {
                    Elements::BF16(vec![0x8000, if finite { 0x3fa0 } else { 0x7fc2 }])
                }
                FloatFormat::F128 => Elements::F128(vec![
                    1 << 127,
                    if finite {
                        0x3fff << 112
                    } else {
                        0x7fff_8000_0000_0000_0000_0000_0000_0042
                    },
                ]),
                FloatFormat::F32 => Elements::F32(vec![
                    (-0.0_f32).to_bits(),
                    if finite {
                        1.25_f32.to_bits()
                    } else {
                        0x7fc0_0042
                    },
                ]),
                FloatFormat::F64 => Elements::F64(vec![
                    (-0.0_f64).to_bits(),
                    if finite {
                        1.25_f64.to_bits()
                    } else {
                        0x7ff8_0000_0000_0042
                    },
                ]),
            };
            let payload = RuntimeDenseNumericPayload::try_new(ty, vec![1, 2], elements).unwrap();
            let value = RuntimeValue::try_from(&payload).unwrap();
            for expected in 0..types.len() {
                let semantic = program.runtime_types[expected].semantic_identity();
                let native = plan.type_table().id_for_semantic(semantic).unwrap();
                let awbc = AwbcTypeId(u32::try_from(expected).unwrap());
                assert_eq!(
                    program.const_value_digest(awbc, &value, limits).is_ok(),
                    expected == index
                );
                assert_eq!(
                    program.validate_live_value(awbc, &value, limits).is_ok(),
                    expected == index
                );
                assert_eq!(
                    plan.validate_live_value(native, &value, limits).is_ok(),
                    expected == index
                );
                assert_eq!(
                    program
                        .validate_snapshot_value(awbc, &value, limits)
                        .is_ok(),
                    expected == index
                );
                assert_eq!(
                    plan.validate_snapshot_value(native, &value, limits).is_ok(),
                    expected == index
                );
                assert_eq!(
                    admits(&program, awbc.0, &value).is_ok(),
                    expected == index && finite
                );
                assert_eq!(
                    plan.accepts_value(native, &value, limits).is_ok(),
                    expected == index && finite
                );
                assert_eq!(
                    crate::entry::RuntimeTypeSchema::DenseNumeric(types[expected])
                        .validate_value(&value, limits)
                        .is_ok(),
                    expected == index && finite
                );
                assert_eq!(
                    crate::awbc::vm::runtime_value_view_matches_type(
                        &program,
                        value.view(),
                        awbc,
                        0,
                    ),
                    expected == index
                );
            }
            for owner in [
                RuntimeProgramOwner::Plan(std::sync::Arc::new(plan.clone())),
                RuntimeProgramOwner::Awbc(std::sync::Arc::new(program.clone())),
            ] {
                let image = crate::value::AwbcRuntimeValueSnapshot::from_runtime_value_for_program(
                    &value, &owner,
                )
                .unwrap();
                let restored = image.into_runtime_value_for_program(&owner).unwrap();
                assert_eq!(
                    RuntimeDenseNumericPayload::try_from(&restored).unwrap(),
                    payload
                );
            }
        }
    }
}

fn range_programs() -> (AwbcProgram, crate::plan::RuntimePlan) {
    use crate::plan::{
        RuntimePlanBuilder, RuntimePlanTypeProjection as Projection, RuntimePlanTypeSeed,
    };
    use crate::value::{RuntimeSignedIntWidth, RuntimeUnsignedIntWidth};
    let program = program([
        Type::Int(AwbcSignedIntKind::I16),
        Type::UInt(AwbcUnsignedIntKind::U16),
        Type::Range(AwbcTypeId(0)),
        Type::Range(AwbcTypeId(1)),
        Type::Iterator(AwbcTypeId(0)),
        Type::Iterator(AwbcTypeId(1)),
    ]);
    let identity = |index: usize| program.runtime_types[index].semantic_identity();
    let mut builder = RuntimePlanBuilder::new();
    builder
        .admit_type_batch(
            [
                RuntimePlanTypeSeed::new(
                    identity(0),
                    Projection::Signed(RuntimeSignedIntWidth::I16),
                ),
                RuntimePlanTypeSeed::new(
                    identity(1),
                    Projection::Unsigned(RuntimeUnsignedIntWidth::U16),
                ),
                RuntimePlanTypeSeed::new(identity(2), Projection::Range(identity(0))),
                RuntimePlanTypeSeed::new(identity(3), Projection::Range(identity(1))),
                RuntimePlanTypeSeed::new(identity(4), Projection::Iterator(identity(0))),
                RuntimePlanTypeSeed::new(identity(5), Projection::Iterator(identity(1))),
            ],
            [],
        )
        .unwrap();
    let plan = builder.finish().unwrap();
    (program, plan)
}

#[test]
fn range_width_admission_agrees_with_native_for_bounded_and_partial_ranges() {
    use crate::value::RuntimeRange;
    let (program, plan) = range_programs();
    let identity = |index: usize| program.runtime_types[index].semantic_identity();
    let limits = RuntimeSchemaLimits::engine_default();
    let signed = |start, end| {
        RuntimeValue::Range(RuntimeRange::Int {
            start,
            end,
            inclusive: true,
        })
    };
    let unsigned = |start, end| {
        RuntimeValue::Range(RuntimeRange::UInt {
            start,
            end,
            inclusive: false,
        })
    };
    for (type_index, cases) in [
        (
            2,
            vec![
                (
                    signed(Some(RuntimeInt::I16(1)), Some(RuntimeInt::I16(3))),
                    true,
                ),
                (signed(None, Some(RuntimeInt::I16(3))), true),
                (signed(Some(RuntimeInt::I16(1)), None), true),
                (
                    signed(Some(RuntimeInt::I16(1)), Some(RuntimeInt::I32(3))),
                    false,
                ),
                (signed(Some(RuntimeInt::I32(1)), None), false),
                (signed(None, None), false),
                (
                    unsigned(Some(RuntimeUInt::U16(1)), Some(RuntimeUInt::U16(3))),
                    false,
                ),
            ],
        ),
        (
            3,
            vec![
                (
                    unsigned(Some(RuntimeUInt::U16(1)), Some(RuntimeUInt::U16(3))),
                    true,
                ),
                (unsigned(None, Some(RuntimeUInt::U16(3))), true),
                (unsigned(Some(RuntimeUInt::U16(1)), None), true),
                (
                    unsigned(Some(RuntimeUInt::U16(1)), Some(RuntimeUInt::U32(3))),
                    false,
                ),
                (unsigned(Some(RuntimeUInt::U32(1)), None), false),
                (unsigned(None, None), false),
                (
                    signed(Some(RuntimeInt::I16(1)), Some(RuntimeInt::I16(3))),
                    false,
                ),
            ],
        ),
    ] {
        let plan_type = plan
            .type_table()
            .id_for_semantic(identity(type_index))
            .unwrap();
        let awbc_type = AwbcTypeId(u32::try_from(type_index).unwrap());
        for (value, accepted) in cases {
            assert_eq!(
                program
                    .validate_live_value(awbc_type, &value, limits)
                    .is_ok(),
                accepted
            );
            assert_eq!(
                plan.validate_live_value(plan_type, &value, limits).is_ok(),
                accepted
            );
            assert!(admits(&program, awbc_type.0, &value).is_err());
        }
    }
}

#[test]
fn live_iterator_admission_checks_each_remaining_tuple_item() {
    let program = program([
        Type::Int(AwbcSignedIntKind::I32),
        Type::String,
        Type::Tuple(vec![AwbcTypeId(0), AwbcTypeId(1)]),
        Type::Iterator(AwbcTypeId(2)),
    ]);
    let iterator = |items| RuntimeValue::Iterator(RuntimeIterator::values(items));
    let valid = iterator(vec![RuntimeValue::Tuple(vec![
        RuntimeValue::Int(RuntimeInt::I32(1)),
        RuntimeValue::String("first".to_owned()),
    ])]);
    let limits = RuntimeSchemaLimits::engine_default();
    assert!(
        program
            .validate_live_value(AwbcTypeId(3), &valid, limits)
            .is_ok()
    );
    assert!(
        program
            .validate_live_value(AwbcTypeId(3), &iterator(vec![]), limits)
            .is_ok()
    );
    for invalid in [
        iterator(vec![RuntimeValue::Unit]),
        iterator(vec![RuntimeValue::Tuple(vec![RuntimeValue::Int(
            RuntimeInt::I32(1),
        )])]),
        iterator(vec![RuntimeValue::Tuple(vec![
            RuntimeValue::Int(RuntimeInt::I64(1)),
            RuntimeValue::String("first".to_owned()),
        ])]),
    ] {
        assert!(
            program
                .validate_live_value(AwbcTypeId(3), &invalid, limits)
                .is_err()
        );
    }
    assert!(admits(&program, 3, &valid).is_err());
    program
        .validate_snapshot_value(AwbcTypeId(3), &valid, limits)
        .unwrap();
}

#[test]
fn range_snapshot_byte_budget_and_restore_preserve_both_program_owners() {
    use crate::value::{AwbcRuntimeValueSnapshot, RuntimeRange};
    let (program, plan) = range_programs();
    let identity = program.runtime_types[2].semantic_identity();
    let value = RuntimeValue::Range(RuntimeRange::Int {
        start: Some(RuntimeInt::I16(1)),
        end: Some(RuntimeInt::I16(3)),
        inclusive: true,
    });
    let exact = RuntimeSchemaLimits {
        max_encoded_bytes: 40,
        ..RuntimeSchemaLimits::engine_default()
    };
    for owner in [
        RuntimeProgramOwner::Plan(std::sync::Arc::new(plan)),
        RuntimeProgramOwner::Awbc(std::sync::Arc::new(program)),
    ] {
        owner
            .types()
            .validate_snapshot_value(identity, &value, exact)
            .unwrap();
        assert!(
            owner
                .types()
                .validate_snapshot_value(
                    identity,
                    &value,
                    RuntimeSchemaLimits {
                        max_encoded_bytes: 39,
                        ..exact
                    }
                )
                .is_err()
        );
        let image =
            AwbcRuntimeValueSnapshot::from_runtime_value_for_program(&value, &owner).unwrap();
        let bytes = serde_json::to_vec(&image).unwrap();
        let decoded: AwbcRuntimeValueSnapshot = serde_json::from_slice(&bytes).unwrap();
        let restored = decoded.into_runtime_value_for_program(&owner).unwrap();
        let RuntimeValue::Range(range) = restored else {
            panic!("restored range")
        };
        let mut iterator = range.into_iterator().unwrap();
        assert_eq!(iterator.next(), Some(RuntimeValue::Int(RuntimeInt::I16(1))));
        assert_eq!(iterator.next(), Some(RuntimeValue::Int(RuntimeInt::I16(2))));
        assert_eq!(iterator.next(), Some(RuntimeValue::Int(RuntimeInt::I16(3))));
        assert_eq!(iterator.next(), None);
    }
}

#[test]
fn range_iterator_snapshot_preserves_terminal_width_overflow() {
    use crate::value::{AwbcRuntimeValueSnapshot, RuntimeRange};
    let (program, plan) = range_programs();
    let signed = program.runtime_types[4].semantic_identity();
    let unsigned = program.runtime_types[5].semantic_identity();
    let exact = RuntimeSchemaLimits {
        max_encoded_bytes: 37,
        ..RuntimeSchemaLimits::engine_default()
    };
    for owner in [
        RuntimeProgramOwner::Plan(std::sync::Arc::new(plan)),
        RuntimeProgramOwner::Awbc(std::sync::Arc::new(program)),
    ] {
        for (identity, range, expected) in [
            (
                signed,
                RuntimeRange::Int {
                    start: Some(RuntimeInt::I16(i16::MAX)),
                    end: Some(RuntimeInt::I16(i16::MAX)),
                    inclusive: true,
                },
                RuntimeValue::Int(RuntimeInt::I16(i16::MAX)),
            ),
            (
                unsigned,
                RuntimeRange::UInt {
                    start: Some(RuntimeUInt::U16(u16::MAX)),
                    end: Some(RuntimeUInt::U16(u16::MAX)),
                    inclusive: true,
                },
                RuntimeValue::UInt(RuntimeUInt::U16(u16::MAX)),
            ),
        ] {
            let mut iterator = range.into_iterator().unwrap();
            assert_eq!(iterator.next(), Some(expected));
            for exhausted in [false, true] {
                if exhausted {
                    assert_eq!(iterator.next(), None);
                }
                let value = RuntimeValue::Iterator(iterator.clone());
                owner
                    .types()
                    .validate_snapshot_value(identity, &value, exact)
                    .unwrap();
                assert!(
                    owner
                        .types()
                        .validate_snapshot_value(
                            identity,
                            &value,
                            RuntimeSchemaLimits {
                                max_encoded_bytes: 36,
                                ..exact
                            }
                        )
                        .is_err()
                );
                let image =
                    AwbcRuntimeValueSnapshot::from_runtime_value_for_program(&value, &owner)
                        .unwrap();
                let bytes = serde_json::to_vec(&image).unwrap();
                let decoded: AwbcRuntimeValueSnapshot = serde_json::from_slice(&bytes).unwrap();
                let RuntimeValue::Iterator(mut restored) =
                    decoded.into_runtime_value_for_program(&owner).unwrap()
                else {
                    panic!("restored range iterator");
                };
                assert_eq!(restored.next(), None);
            }
        }
    }
}

#[test]
fn range_iterator_admission_and_restore_reject_forged_cursors() {
    use crate::value::{AwbcRuntimeValueSnapshot, RuntimeSignedIntWidth, RuntimeUnsignedIntWidth};
    let (program, plan) = range_programs();
    let signed = program.runtime_types[4].semantic_identity();
    let unsigned = program.runtime_types[5].semantic_identity();
    let limits = RuntimeSchemaLimits::engine_default();
    for owner in [
        RuntimeProgramOwner::Plan(std::sync::Arc::new(plan)),
        RuntimeProgramOwner::Awbc(std::sync::Arc::new(program)),
    ] {
        for (identity, range) in [
            (
                signed,
                RuntimeRangeIterator::Int {
                    width: RuntimeSignedIntWidth::I16,
                    current: 0,
                    end: i128::from(i16::MAX) + 1,
                    inclusive: true,
                    done: false,
                },
            ),
            (
                signed,
                RuntimeRangeIterator::Int {
                    width: RuntimeSignedIntWidth::I16,
                    current: i128::from(i16::MAX) + 2,
                    end: i128::from(i16::MAX),
                    inclusive: true,
                    done: false,
                },
            ),
            (
                signed,
                RuntimeRangeIterator::Int {
                    width: RuntimeSignedIntWidth::I16,
                    current: 0,
                    end: 3,
                    inclusive: true,
                    done: true,
                },
            ),
            (
                unsigned,
                RuntimeRangeIterator::UInt {
                    width: RuntimeUnsignedIntWidth::U16,
                    current: u128::from(u16::MAX) + 1,
                    end: u128::from(u16::MAX),
                    inclusive: false,
                    done: false,
                },
            ),
        ] {
            let value = RuntimeValue::Iterator(RuntimeIterator::Range(range.clone()));
            assert!(
                owner
                    .types()
                    .validate_live_value(identity, &value, limits)
                    .is_err()
            );
            assert!(
                AwbcRuntimeValueSnapshot::from_runtime_value_for_program(&value, &owner).is_err()
            );
            let forged = serde_json::json!({"Iterator":{"Range":range}});
            let decoded: AwbcRuntimeValueSnapshot = serde_json::from_value(forged).unwrap();
            assert!(decoded.into_runtime_value_for_program(&owner).is_err());
        }
    }
}

#[test]
fn record_names_ids_order_and_nested_types_are_checked() {
    let mut program = program([
        Type::Bool,
        Type::Record {
            public_id: None,
            fields: vec![AwbcRecordField {
                field: RuntimeRecordFieldId::try_from_zero_based_ordinal(0).unwrap(),
                name: Some(AwbcStringId(0)),
                ty: AwbcTypeId(0),
            }],
        },
    ]);
    program.strings = vec!["flag".to_owned(), "different".to_owned()];
    let value = |name: &str, value| {
        RuntimeValue::Record(RuntimeRecordValue::try_new(vec![(name.to_owned(), value)]).unwrap())
    };
    let good = value("flag", RuntimeValue::Bool(true));
    assert_eq!(
        admits(&program, 1, &good).unwrap(),
        good.try_digest(10_000).unwrap()
    );
    assert!(matches!(
        admits(&program, 1, &value("different", RuntimeValue::Bool(true))),
        Err(AwbcValueAdmissionError::Value {
            source: RuntimeSchemaError::RecordField { ordinal: 0, .. },
            ..
        })
    ));
    assert!(
        matches!(admits(&program, 1, &value("flag", RuntimeValue::Unit)), Err(AwbcValueAdmissionError::Value { source: RuntimeSchemaError::Type { path, .. }, .. }) if path == "$.flag")
    );
    let Type::Record { mut fields, .. } = program.runtime_types[1].shape().clone() else {
        unreachable!()
    };
    fields[0].field = RuntimeRecordFieldId::try_from_zero_based_ordinal(1).unwrap();
    program.runtime_types[1] = AwbcRuntimeType::new(
        program.runtime_types[1].semantic_identity(),
        Type::Record {
            public_id: None,
            fields,
        },
    );
    assert!(admits(&program, 1, &good).is_err());
}

#[test]
fn opaque_nominal_headers_cannot_substitute_for_record_domains() {
    let mut program = program([Type::Nominal {
        public_id: AwbcStringId(0),
        layout: [5; 32],
        arguments: vec![],
    }]);
    program.strings.push("fixture.HeaderOnly".to_owned());
    let value = RuntimeValue::NominalRecord(RuntimeNominalRecordValue::new(
        RuntimeNominalTypeId::try_new("fixture.HeaderOnly").unwrap(),
        program.runtime_types[0].semantic_identity(),
        TypeLayoutHash::from_bytes([5; 32]),
        vec![RuntimeValue::Bool(true)],
    ));
    assert!(admits(&program, 0, &value).is_err());
    assert!(matches!(
        admits(&program, 99, &value),
        Err(AwbcValueAdmissionError::UnknownType { ty: AwbcTypeId(99) })
    ));
}

#[test]
fn borrowed_dense_bytes_and_maps_preserve_value_predicates() {
    use crate::entry::RuntimeTypeSchema;
    use crate::plan::{RuntimePlanBuilder, RuntimePlanTypeProjection, RuntimePlanTypeSeed};
    use crate::value::RuntimeSignedIntWidth;
    let program = program([
        Type::Bytes,
        Type::UInt(AwbcUnsignedIntKind::U8),
        Type::Sequence {
            kind: crate::plan::RuntimePlanSequenceKind::Vec,
            item: AwbcTypeId(1),
        },
        Type::String,
        Type::Int(AwbcSignedIntKind::I16),
        Type::Map {
            kind: crate::entry::RuntimeMapKind::Ordered,
            key: AwbcTypeId(3),
            value: AwbcTypeId(4),
        },
    ]);
    let bytes = RuntimeValue::Seq(RuntimeSeq::values(vec![
        RuntimeValue::UInt(RuntimeUInt::U8(3)),
        RuntimeValue::UInt(RuntimeUInt::U8(4)),
    ]));
    assert_eq!(
        admits(&program, 0, &bytes).unwrap(),
        admits(&program, 2, &bytes).unwrap()
    );
    let dense = RuntimeValue::Seq(RuntimeSeq::dense_u8(vec![3, 4]));
    assert_eq!(
        admits(&program, 0, &bytes).unwrap(),
        admits(&program, 0, &dense).unwrap()
    );
    assert!(
        admits(
            &program,
            0,
            &RuntimeValue::Seq(RuntimeSeq::dense_u16(vec![3, 4]))
        )
        .is_err()
    );
    let map = |key, value| {
        RuntimeValue::Seq(RuntimeSeq::values(vec![RuntimeValue::Tuple(vec![
            key, value,
        ])]))
    };
    let source_schema = RuntimeTypeSchema::Map {
        kind: crate::entry::schema::RuntimeMapKind::Ordered,
        key: Box::new(RuntimeTypeSchema::String),
        value: Box::new(RuntimeTypeSchema::I16),
    };
    let mut builder = RuntimePlanBuilder::new();
    let identities = [3, 4, 5].map(|index| program.runtime_types[index].semantic_identity());
    builder
        .admit_type_batch(
            [
                RuntimePlanTypeSeed::new(identities[0], RuntimePlanTypeProjection::String),
                RuntimePlanTypeSeed::new(
                    identities[1],
                    RuntimePlanTypeProjection::Signed(RuntimeSignedIntWidth::I16),
                ),
                RuntimePlanTypeSeed::new(
                    identities[2],
                    RuntimePlanTypeProjection::Map {
                        kind: crate::entry::RuntimeMapKind::Ordered,
                        key: identities[0],
                        value: identities[1],
                    },
                ),
            ],
            [],
        )
        .unwrap();
    let plan = builder.finish().unwrap();
    let plan_type = plan.type_table().id_for_semantic(identities[2]).unwrap();
    let good = map(
        RuntimeValue::String("key".to_owned()),
        RuntimeValue::Int(RuntimeInt::I16(12)),
    );
    let limits = RuntimeSchemaLimits::engine_default();
    let source_digest = source_schema.validate_value(&good, limits).unwrap();
    assert_eq!(
        plan.accepts_value(plan_type, &good, limits).unwrap(),
        source_digest
    );
    assert_eq!(admits(&program, 5, &good).unwrap(), source_digest);
    assert!(
        admits(
            &program,
            5,
            &map(
                RuntimeValue::String("key".to_owned()),
                RuntimeValue::Int(RuntimeInt::I16(12))
            )
        )
        .is_ok()
    );
    assert!(
        admits(
            &program,
            5,
            &map(
                RuntimeValue::Bool(true),
                RuntimeValue::Int(RuntimeInt::I16(12))
            )
        )
        .is_err()
    );
    assert!(
        admits(
            &program,
            5,
            &map(
                RuntimeValue::String("key".to_owned()),
                RuntimeValue::Int(RuntimeInt::I64(12))
            )
        )
        .is_err()
    );
    assert!(
        admits(
            &program,
            5,
            &RuntimeValue::Seq(RuntimeSeq::values(vec![RuntimeValue::Tuple(vec![])]))
        )
        .is_err()
    );
}

#[test]
fn choices_share_work_and_require_exactly_one_complete_match() {
    let program = program([
        Type::Bool,
        Type::String,
        Type::Dynamic,
        Type::Choice(vec![AwbcTypeId(0), AwbcTypeId(1)]),
        Type::Choice(vec![AwbcTypeId(0), AwbcTypeId(2)]),
        Type::Choice(vec![AwbcTypeId(5)]),
    ]);
    assert!(admits(&program, 3, &RuntimeValue::Bool(true)).is_ok());
    assert!(matches!(
        admits(&program, 4, &RuntimeValue::Bool(true)),
        Err(AwbcValueAdmissionError::Value {
            source: RuntimeSchemaError::ChoiceAmbiguous { .. },
            ..
        })
    ));
    assert!(matches!(
        admits(&program, 3, &RuntimeValue::Unit),
        Err(AwbcValueAdmissionError::Value {
            source: RuntimeSchemaError::ChoiceNoMatch { .. },
            ..
        })
    ));
    let limits = RuntimeSchemaLimits {
        max_validation_work: 3,
        ..RuntimeSchemaLimits::engine_default()
    };
    assert!(matches!(
        program.accepts_value(AwbcTypeId(5), &RuntimeValue::Bool(true), limits),
        Err(AwbcValueAdmissionError::Value {
            source: RuntimeSchemaError::ValidationWork { consumed: 4, .. },
            ..
        })
    ));
}

#[test]
fn bounds_and_dangling_references_fail_without_a_digest() {
    let program = program([
        Type::String,
        Type::Tuple(vec![AwbcTypeId(99)]),
        Type::Sequence {
            kind: crate::plan::RuntimePlanSequenceKind::Vec,
            item: AwbcTypeId(0),
        },
    ]);
    assert!(admits(&program, 1, &RuntimeValue::Tuple(vec![RuntimeValue::Unit])).is_err());
    let value = RuntimeValue::Seq(RuntimeSeq::values(vec![RuntimeValue::String(
        "four".to_owned(),
    )]));
    for limits in [
        RuntimeSchemaLimits {
            max_nodes: 1,
            ..RuntimeSchemaLimits::engine_default()
        },
        RuntimeSchemaLimits {
            max_string_bytes: 3,
            ..RuntimeSchemaLimits::engine_default()
        },
        RuntimeSchemaLimits {
            max_encoded_bytes: 1,
            ..RuntimeSchemaLimits::engine_default()
        },
    ] {
        assert!(
            program
                .accepts_value(AwbcTypeId(2), &value, limits)
                .is_err()
        );
    }
}

#[test]
fn nominal_variant_correlates_every_owner_atom_and_the_complete_case_row() {
    let mut program = program([
        Type::Bool,
        Type::Variant {
            owner: AwbcVariantIdentity::Nominal {
                public_id: AwbcStringId(0),
                layout: [7; 32],
            },
            arguments: vec![],
            cases: vec![
                AwbcVariantCase {
                    name: AwbcStringId(1),
                    payload: Some(AwbcTypeId(0)),
                },
                AwbcVariantCase {
                    name: AwbcStringId(2),
                    payload: None,
                },
            ],
        },
    ]);
    program.strings = vec![
        "fixture.Cases".to_owned(),
        "Full".to_owned(),
        "Empty".to_owned(),
        String::new(),
    ];
    let authority = crate::task::RuntimeProgramOwner::Awbc(std::sync::Arc::new(program.clone()));
    let good = authority
        .types()
        .try_variant_value(
            RuntimeSemanticTypeId::from_bytes([1; 32]),
            0,
            Some(RuntimeValue::Bool(true)),
            RuntimeSchemaLimits::engine_default(),
        )
        .unwrap();
    assert!(admits(&program, 1, &good).is_ok());
    for changed in 0..6 {
        let mut value = crate::value::AwbcRuntimeValueSnapshot::from_runtime_value_for_program(
            &good, &authority,
        )
        .unwrap();
        let crate::value::AwbcRuntimeValueSnapshot::Variant {
            owner:
                RuntimeVariantIdentity::Nominal {
                    nominal,
                    semantic_identity,
                    layout,
                },
            ordinal,
            name,
            payload,
            ..
        } = &mut value
        else {
            unreachable!()
        };
        match changed {
            0 => *nominal = RuntimeNominalTypeId::try_new("fixture.Other").unwrap(),
            1 => *semantic_identity = RuntimeSemanticTypeId::from_bytes([9; 32]),
            2 => *layout = TypeLayoutHash::from_bytes([9; 32]),
            3 => *ordinal = 1,
            4 => *name = "Empty".to_owned(),
            5 => *payload = Some(Box::new(crate::value::AwbcRuntimeValueSnapshot::Unit)),
            _ => unreachable!(),
        }
        assert!(
            value.into_runtime_value_for_program(&authority).is_err(),
            "{changed}"
        );
    }
    for name in [AwbcStringId(1), AwbcStringId(3), AwbcStringId(99)] {
        let mut candidate = program.clone();
        let Type::Variant {
            owner,
            arguments,
            mut cases,
        } = candidate.runtime_types[1].shape().clone()
        else {
            unreachable!()
        };
        cases[1].name = name;
        candidate.runtime_types[1] = AwbcRuntimeType::new(
            candidate.runtime_types[1].semantic_identity(),
            Type::Variant {
                owner,
                arguments,
                cases,
            },
        );
        assert!(admits(&candidate, 1, &good).is_err());
        assert!(candidate.checked_type(AwbcTypeId(1)).is_err());
    }
}
