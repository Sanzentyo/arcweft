use super::constant_value;
use crate::awbc::codec::AwbcDecodeBudget;
use crate::awbc::schema::{AwbcConstant, AwbcConstantId, AwbcProgram};
use crate::math::{FloatFormat, RuntimeDenseNumericType as Dense};
use crate::math::{RuntimeDenseNumericElements, RuntimeDenseNumericPayload};

#[test]
fn dense_constant_artifact_materialization_keeps_container_width_and_ieee_bits() {
    let bits16 = vec![0x8000, 0x7e01, 0x7c00];
    let bits32 = vec![0x8000_0000, 0x7fc0_0001, 0x7f80_0000];
    let bits64 = vec![
        0x8000_0000_0000_0000,
        0x7ff8_0000_0000_0001,
        0x7ff0_0000_0000_0000,
    ];
    for ty in Dense::ALL {
        let dimensions = match ty {
            Dense::Matrix(_) => vec![1, 3],
            Dense::Tensor(_) => vec![3],
        };
        let elements = match ty.scalar_format() {
            FloatFormat::F16 => RuntimeDenseNumericElements::F16(bits16.clone()),
            FloatFormat::BF16 => RuntimeDenseNumericElements::BF16(vec![0x8000, 0x7fc1, 0x7f80]),
            FloatFormat::F128 => RuntimeDenseNumericElements::F128(vec![
                1 << 127,
                0x7fff_8000_0000_0000_0000_0000_0000_0001,
                0x7fff << 112,
            ]),
            FloatFormat::F32 => RuntimeDenseNumericElements::F32(bits32.clone()),
            FloatFormat::F64 => RuntimeDenseNumericElements::F64(bits64.clone()),
        };
        let constant = RuntimeDenseNumericPayload::try_new(ty, dimensions, elements).unwrap();
        let program = AwbcProgram {
            constants: vec![AwbcConstant::DenseNumeric(constant.clone())],
            ..AwbcProgram::default()
        };
        let bytes = program.encode_canonical().unwrap();
        let decoded = AwbcProgram::decode_canonical(&bytes, AwbcDecodeBudget::default()).unwrap();
        assert_eq!(decoded.encode_canonical().unwrap(), bytes);
        let value = constant_value(&decoded, AwbcConstantId(0)).unwrap();
        assert_eq!(
            RuntimeDenseNumericPayload::try_from(&value).unwrap(),
            constant
        );
    }
}
