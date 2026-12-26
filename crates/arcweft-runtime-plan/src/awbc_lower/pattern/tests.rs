use super::*;
use crate::awbc_lower::AwbcLowerOptions;
use arcweft_core::entry::RuntimeMapKind;
use arcweft_core::pattern::{RuntimeCheckedType, RuntimeSemanticTypeId};
use arcweft_core::plan::{RuntimePlanBuilder, RuntimePlanTypeSeed};

/// Exercise the same type preflight as real programs. Each expected type uses
/// its own semantic identity so ordinal and identity mix-ups cannot cancel out.
fn check_projections(
    cases: impl IntoIterator<
        Item = (
            RuntimeCheckedType,
            RuntimePlanTypeProjection<RuntimeSemanticTypeId>,
        ),
    >,
) {
    let cases: Vec<_> = cases.into_iter().collect();
    let primitives = [
        RuntimePlanTypeSeed::new(
            RuntimeCheckedType::Bool.semantic_identity_digest(),
            RuntimePlanTypeProjection::Bool,
        ),
        RuntimePlanTypeSeed::new(
            RuntimeCheckedType::String.semantic_identity_digest(),
            RuntimePlanTypeProjection::String,
        ),
    ];
    let mut builder = RuntimePlanBuilder::new();
    builder
        .admit_type_batch(
            primitives
                .into_iter()
                .chain(cases.iter().map(|(checked, projection)| {
                    RuntimePlanTypeSeed::new(checked.semantic_identity_digest(), projection.clone())
                })),
            [],
        )
        .expect("closed primitive and composite types");
    let plan = builder.finish().expect("type-only plan");
    let mut inventory = AwbcInventory::new(AwbcLowerOptions::default());
    preflight_plan_types(&mut inventory, &plan).expect("plan types preflight");
    let expected = cases
        .into_iter()
        .map(|(checked, _)| {
            let ty = inventory
                .semantic_type(checked.semantic_identity_digest())
                .expect("reserved type");
            (ty, checked)
        })
        .collect::<Vec<_>>();
    let ids: std::collections::BTreeSet<_> = expected.iter().map(|(ty, _)| *ty).collect();
    assert_eq!(ids.len(), expected.len());
    let program = inventory.finish();
    for (ty, checked) in expected {
        assert_eq!(program.checked_type(ty).unwrap(), checked);
        if let RuntimeCheckedType::Agent(RuntimeAgentTypeProjection::DataShape(expected_child)) =
            checked
        {
            let AwbcRuntimeTypeShape::Agent(AwbcAgentTypeShape::DataShape(child)) =
                program.runtime_types[ty.index()].shape()
            else {
                panic!("DataShape keeps a typed AWBC child reference")
            };
            assert_eq!(program.checked_type(*child).unwrap(), *expected_child);
        }
    }
}

#[test]
fn agent_probe_results_remain_distinct_through_awbc_interning() {
    check_projections(
        [RuntimeCheckedType::Bool, RuntimeCheckedType::String].map(|result| {
            let id = result.semantic_identity_digest();
            (
                RuntimeCheckedType::Agent(RuntimeAgentTypeProjection::Probe(Box::new(result))),
                RuntimePlanTypeProjection::Agent(RuntimeAgentTypeProjection::Probe(id)),
            )
        }),
    );
}

#[test]
fn data_shape_children_remain_exact_through_awbc_interning() {
    check_projections(
        [RuntimeCheckedType::Bool, RuntimeCheckedType::String].map(|value| {
            let id = value.semantic_identity_digest();
            (
                RuntimeCheckedType::Agent(RuntimeAgentTypeProjection::DataShape(Box::new(value))),
                RuntimePlanTypeProjection::Agent(RuntimeAgentTypeProjection::DataShape(id)),
            )
        }),
    );
}

#[test]
fn checked_array_lengths_remain_distinct_through_awbc_interning_and_projection() {
    check_projections([0, 1, 2, u64::MAX].map(|length| {
        (
            RuntimeCheckedType::Array {
                item: Box::new(RuntimeCheckedType::Bool),
                length,
            },
            RuntimePlanTypeProjection::Array {
                item: RuntimeCheckedType::Bool.semantic_identity_digest(),
                length: arcweft_core::plan::RuntimeArrayLength::Constant(length),
            },
        )
    }));
}

#[test]
fn plan_map_ordering_kind_survives_awbc_type_preflight() {
    for (marker, kind) in [
        (0x31, RuntimeMapKind::Ordered),
        (0x32, RuntimeMapKind::Sorted),
        (0x33, RuntimeMapKind::BTree),
    ] {
        let key = RuntimeSemanticTypeId::from_bytes([0x11; 32]);
        let value = RuntimeSemanticTypeId::from_bytes([0x12; 32]);
        let map = RuntimeSemanticTypeId::from_bytes([marker; 32]);
        let mut builder = RuntimePlanBuilder::new();
        builder
            .admit_type_batch(
                [
                    RuntimePlanTypeSeed::new(key, RuntimePlanTypeProjection::String),
                    RuntimePlanTypeSeed::new(value, RuntimePlanTypeProjection::Bool),
                    RuntimePlanTypeSeed::new(
                        map,
                        RuntimePlanTypeProjection::Map { kind, key, value },
                    ),
                ],
                [],
            )
            .expect("map type graph admits");
        let plan = builder.finish().expect("map-only plan seals");
        let mut inventory = AwbcInventory::new(AwbcLowerOptions::default());
        preflight_plan_types(&mut inventory, &plan).expect("plan types preflight");
        let program = inventory.finish();
        let row = program
            .runtime_types
            .iter()
            .find(|row| row.semantic_identity() == map)
            .expect("map row reaches AWBC");

        assert!(matches!(
            row.shape(),
            AwbcRuntimeTypeShape::Map { kind: actual, .. } if *actual == kind
        ));
    }
}
