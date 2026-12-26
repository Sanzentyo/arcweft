use super::*;
use crate::awbc::schema::{AwbcEffectSet, AwbcSignature, AwbcStringId};
use crate::math::{FloatFormat, MathCallableId as Math, RuntimeDenseNumericType as Dense};
use crate::pattern::RuntimeSemanticTypeId;
use crate::value::{StdFloatCallableId, StdFloatOperation};

#[test]
fn numeric_intrinsics_reject_forged_widths_results_arity_and_effects() {
    use AwbcRuntimeTypeShape as Shape;
    let mut cases = Vec::new();
    for (format, bits) in [
        (FloatFormat::F16, AwbcUnsignedIntKind::U16),
        (FloatFormat::BF16, AwbcUnsignedIntKind::U16),
        (FloatFormat::F32, AwbcUnsignedIntKind::U32),
        (FloatFormat::F64, AwbcUnsignedIntKind::U64),
        (FloatFormat::F128, AwbcUnsignedIntKind::U128),
    ] {
        let scalar = |op| RuntimeIntrinsic::StdFloat(StdFloatCallableId::new(format, op).unwrap());
        let value = || Shape::Float(format);
        let matrix = || Shape::DenseNumeric(Dense::Matrix(format));
        let tensor = || Shape::DenseNumeric(Dense::Tensor(format));
        cases.extend([
            (
                scalar(StdFloatOperation::FromBits),
                1,
                Shape::UInt(bits),
                value(),
            ),
            (
                scalar(StdFloatOperation::ToBits),
                1,
                value(),
                Shape::UInt(bits),
            ),
            (scalar(StdFloatOperation::IsFinite), 1, value(), Shape::Bool),
            (scalar(StdFloatOperation::MulAdd), 3, value(), value()),
            (
                RuntimeIntrinsic::Math(Math::MatMul(format)),
                2,
                matrix(),
                matrix(),
            ),
            (
                RuntimeIntrinsic::Math(Math::MatrixAdd(format)),
                2,
                matrix(),
                matrix(),
            ),
            (
                RuntimeIntrinsic::Math(Math::TensorAdd(format)),
                2,
                tensor(),
                tensor(),
            ),
        ]);
        if format != FloatFormat::F64 {
            cases.push((
                scalar(StdFloatOperation::ToF64),
                1,
                value(),
                Shape::Float(FloatFormat::F64),
            ));
        }
    }
    for (intrinsic, arity, input, output) in cases {
        // The other 16-bit format must be rejected even though both
        // bit-casts use u16. Also exercise every other declared format.
        let wrong_shapes = FloatFormat::ALL
            .into_iter()
            .flat_map(|format| {
                [
                    Shape::Float(format),
                    Shape::DenseNumeric(Dense::Matrix(format)),
                    Shape::DenseNumeric(Dense::Tensor(format)),
                ]
            })
            .chain([
                Shape::UInt(AwbcUnsignedIntKind::U16),
                Shape::UInt(AwbcUnsignedIntKind::U32),
                Shape::UInt(AwbcUnsignedIntKind::U64),
                Shape::UInt(AwbcUnsignedIntKind::U128),
            ])
            .filter(|shape| *shape != input && *shape != output);
        let types: Vec<_> = [input.clone(), output.clone()]
            .into_iter()
            .chain(wrong_shapes)
            .collect();
        let mut program = AwbcProgram {
            runtime_types: types
                .into_iter()
                .enumerate()
                .map(|(i, ty)| {
                    AwbcRuntimeType::new(
                        RuntimeSemanticTypeId::from_bytes([u8::try_from(i + 1).unwrap(); 32]),
                        ty,
                    )
                })
                .collect(),
            strings: vec!["effect".to_owned()],
            effect_sets: vec![
                AwbcEffectSet { effects: vec![] },
                AwbcEffectSet {
                    effects: vec![AwbcStringId(0)],
                },
            ],
            signatures: vec![AwbcSignature {
                params: vec![AwbcTypeId(0); arity],
                result: Some(AwbcTypeId(1)),
                effects: AwbcEffectSetId(0),
            }],
            ..AwbcProgram::default()
        };
        let check = |p: &AwbcProgram| {
            verify_numeric_intrinsic_signature(p, intrinsic, AwbcSignatureId(0), "numeric ABI")
        };
        assert_eq!(check(&program), Ok(()), "{intrinsic:?}");
        for index in 2..=program.runtime_types.len() {
            let wrong = AwbcTypeId(u32::try_from(index).unwrap());
            program.signatures[0].params[arity - 1] = wrong;
            assert!(check(&program).is_err());
            program.signatures[0].params[arity - 1] = AwbcTypeId(0);
            program.signatures[0].result = Some(wrong);
            assert!(check(&program).is_err());
            program.signatures[0].result = Some(AwbcTypeId(1));
        }
        program.signatures[0].params.clear();
        assert!(check(&program).is_err());
        program.signatures[0].params = vec![AwbcTypeId(0); arity];
        program.signatures[0].effects = AwbcEffectSetId(1);
        assert!(check(&program).is_err());
        program.signatures.clear();
        assert!(check(&program).is_err());
    }
}
