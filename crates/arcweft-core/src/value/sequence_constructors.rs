use super::{
    BF16, F16, F128, RecordSeq, RuntimeEntityReference, RuntimeFieldValue, RuntimeSeq,
    RuntimeValue, TupleSeq,
};
use crate::time::LogicalDuration;

pub fn runtime_sequence_repeat_value(value: &RuntimeValue, len: usize) -> RuntimeValue {
    RuntimeValue::Seq(RuntimeSeq::repeat_value(value, len))
}

pub fn runtime_sequence_from_literal_values(values: Vec<RuntimeValue>) -> RuntimeValue {
    RuntimeValue::Seq(RuntimeSeq::from_literals(values))
}

impl RuntimeSeq {
    pub(super) fn from_literals(values: Vec<RuntimeValue>) -> Self {
        let len = values.len();
        match values.first() {
            Some(RuntimeValue::Tuple(first)) => {
                let width = first.len();
                if !values
                    .iter()
                    .all(|v| matches!(v, RuntimeValue::Tuple(row) if row.len() == width))
                {
                    return Self::Values(values);
                }
                let columns = transpose(values, width, |value| {
                    let RuntimeValue::Tuple(row) = value else {
                        unreachable!("only tuples of the admitted width reach the transpose");
                    };
                    row.into_iter()
                });
                Self::TupleColumns(
                    TupleSeq::new(len, columns)
                        .expect("each tuple contributes one value to every column"),
                )
            }
            Some(RuntimeValue::Record(first)) => {
                if !values
                    .iter()
                    .all(|v| matches!(v, RuntimeValue::Record(row) if first.same_layout(row)))
                {
                    return Self::Values(values);
                }
                let names: Vec<_> = first.iter().map(|field| field.name().to_owned()).collect();
                let columns = transpose(values, names.len(), |value| {
                    let RuntimeValue::Record(row) = value else {
                        unreachable!("only records of the admitted layout reach the transpose");
                    };
                    row.into_iter().map(RuntimeFieldValue::into_value)
                });
                let fields = names.into_iter().zip(columns).collect();
                Self::RecordColumns(
                    RecordSeq::try_from_accepted_fields(len, fields)
                        .expect("each record retains its field identities and column lengths"),
                )
            }
            _ => Self::pack_scalars(values),
        }
    }
}

// Validate the complete layout before moving a single field. Columns recurse
// through the typed sequence constructor, including nested and empty rows.
fn transpose<I: Iterator<Item = RuntimeValue>>(
    rows: Vec<RuntimeValue>,
    width: usize,
    into_fields: impl Fn(RuntimeValue) -> I,
) -> Vec<RuntimeSeq> {
    let mut columns: Vec<_> = (0..width).map(|_| Vec::with_capacity(rows.len())).collect();
    for row in rows {
        for (column, field) in columns.iter_mut().zip(into_fields(row)) {
            column.push(field);
        }
    }
    columns.into_iter().map(RuntimeSeq::from_literals).collect()
}

pub fn runtime_sequence_dense_units(len: usize) -> RuntimeValue {
    RuntimeValue::Seq(RuntimeSeq::dense_units(len))
}

pub fn runtime_sequence_dense_i64(values: Vec<i64>) -> RuntimeValue {
    RuntimeValue::Seq(RuntimeSeq::dense_i64(values))
}

pub fn runtime_sequence_dense_i128(values: Vec<i128>) -> RuntimeValue {
    RuntimeValue::Seq(RuntimeSeq::dense_i128(values))
}

pub fn runtime_sequence_dense_isize(values: Vec<i64>) -> RuntimeValue {
    RuntimeValue::Seq(RuntimeSeq::dense_isize(values))
}

pub fn runtime_sequence_dense_i8(values: Vec<i8>) -> RuntimeValue {
    RuntimeValue::Seq(RuntimeSeq::dense_i8(values))
}

pub fn runtime_sequence_dense_i16(values: Vec<i16>) -> RuntimeValue {
    RuntimeValue::Seq(RuntimeSeq::dense_i16(values))
}

pub fn runtime_sequence_dense_i32(values: Vec<i32>) -> RuntimeValue {
    RuntimeValue::Seq(RuntimeSeq::dense_i32(values))
}

pub fn runtime_sequence_dense_u8(values: Vec<u8>) -> RuntimeValue {
    RuntimeValue::Seq(RuntimeSeq::dense_u8(values))
}

pub fn runtime_sequence_dense_u16(values: Vec<u16>) -> RuntimeValue {
    RuntimeValue::Seq(RuntimeSeq::dense_u16(values))
}

pub fn runtime_sequence_dense_u32(values: Vec<u32>) -> RuntimeValue {
    RuntimeValue::Seq(RuntimeSeq::dense_u32(values))
}

pub fn runtime_sequence_dense_u64(values: Vec<u64>) -> RuntimeValue {
    RuntimeValue::Seq(RuntimeSeq::dense_u64(values))
}

pub fn runtime_sequence_dense_u128(values: Vec<u128>) -> RuntimeValue {
    RuntimeValue::Seq(RuntimeSeq::dense_u128(values))
}

pub fn runtime_sequence_dense_usize(values: Vec<u64>) -> RuntimeValue {
    RuntimeValue::Seq(RuntimeSeq::dense_usize(values))
}

pub fn runtime_sequence_dense_f16(values: Vec<F16>) -> RuntimeValue {
    RuntimeValue::Seq(RuntimeSeq::dense_f16(values))
}

pub fn runtime_sequence_dense_bf16(values: Vec<BF16>) -> RuntimeValue {
    RuntimeValue::Seq(RuntimeSeq::dense_bf16(values))
}

pub fn runtime_sequence_dense_f128(values: Vec<F128>) -> RuntimeValue {
    RuntimeValue::Seq(RuntimeSeq::dense_f128(values))
}

pub fn runtime_sequence_dense_f32(values: Vec<f32>) -> RuntimeValue {
    RuntimeValue::Seq(RuntimeSeq::dense_f32(values))
}

pub fn runtime_sequence_dense_f64(values: Vec<f64>) -> RuntimeValue {
    RuntimeValue::Seq(RuntimeSeq::dense_f64(values))
}

pub fn runtime_sequence_dense_bool(values: Vec<bool>) -> RuntimeValue {
    RuntimeValue::Seq(RuntimeSeq::dense_bool(values))
}

pub fn runtime_sequence_dense_bytes(values: Vec<u8>) -> RuntimeValue {
    RuntimeValue::Seq(RuntimeSeq::dense_bytes(values))
}

pub fn runtime_sequence_dense_chars(values: Vec<char>) -> RuntimeValue {
    RuntimeValue::Seq(RuntimeSeq::dense_chars(values))
}

pub fn runtime_sequence_dense_durations(values: Vec<LogicalDuration>) -> RuntimeValue {
    RuntimeValue::Seq(RuntimeSeq::dense_durations(values))
}

pub fn runtime_sequence_dense_strings(values: Vec<String>) -> RuntimeValue {
    RuntimeValue::Seq(RuntimeSeq::dense_strings(values))
}

pub fn runtime_sequence_dense_entity_refs(values: Vec<RuntimeEntityReference>) -> RuntimeValue {
    RuntimeValue::Seq(RuntimeSeq::dense_entity_refs(values))
}
