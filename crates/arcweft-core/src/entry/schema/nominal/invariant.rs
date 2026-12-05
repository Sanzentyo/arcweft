//! Value constraints over the lengths of fields in a checked record.

use std::num::NonZeroU64;

use serde::{Deserialize, Serialize};

use crate::entry::RuntimeSchemaError;
use crate::value::{RuntimeNominalRecordView, RuntimeRecordFieldId, RuntimeValueView};

/// Comparison of a nonnegative collection length or remainder with a constant.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[repr(u8)]
pub enum RuntimeLengthComparison {
    Equal = 0,
    NotEqual = 1,
    Less = 2,
    LessOrEqual = 3,
    Greater = 4,
    GreaterOrEqual = 5,
}

impl RuntimeLengthComparison {
    pub(crate) const fn from_tag(tag: u8) -> Option<Self> {
        match tag {
            0 => Some(Self::Equal),
            1 => Some(Self::NotEqual),
            2 => Some(Self::Less),
            3 => Some(Self::LessOrEqual),
            4 => Some(Self::Greater),
            5 => Some(Self::GreaterOrEqual),
            _ => None,
        }
    }
}

/// One conjunct of a record invariant. The field ID refers to the source
/// declaration's checked layout, independent of construction argument order.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct RuntimeRecordLengthInvariant {
    field: RuntimeRecordFieldId,
    divisor: Option<NonZeroU64>,
    comparison: RuntimeLengthComparison,
    limit: u64,
}

impl RuntimeRecordLengthInvariant {
    pub const fn new(
        field: RuntimeRecordFieldId,
        divisor: Option<NonZeroU64>,
        comparison: RuntimeLengthComparison,
        limit: u64,
    ) -> Self {
        Self {
            field,
            divisor,
            comparison,
            limit,
        }
    }

    pub const fn field(self) -> RuntimeRecordFieldId {
        self.field
    }

    pub const fn divisor(self) -> Option<NonZeroU64> {
        self.divisor
    }

    pub const fn comparison(self) -> RuntimeLengthComparison {
        self.comparison
    }

    pub const fn limit(self) -> u64 {
        self.limit
    }

    /// Tests the same condition used by compile-time and runtime admission.
    pub const fn accepts_length(self, length: u64) -> bool {
        let value = match self.divisor {
            Some(divisor) => length % divisor.get(),
            None => length,
        };
        match self.comparison {
            RuntimeLengthComparison::Equal => value == self.limit,
            RuntimeLengthComparison::NotEqual => value != self.limit,
            RuntimeLengthComparison::Less => value < self.limit,
            RuntimeLengthComparison::LessOrEqual => value <= self.limit,
            RuntimeLengthComparison::Greater => value > self.limit,
            RuntimeLengthComparison::GreaterOrEqual => value >= self.limit,
        }
    }
    /// Entails this condition after increasing an admitted length by `added`.
    /// A successful append has a representable length. An exact starting
    /// length must also produce a representable result here.
    pub fn follows_after_append(self, before: Self, added: u64) -> bool {
        if before.divisor.is_none() && before.comparison == RuntimeLengthComparison::Equal {
            return before
                .limit
                .checked_add(added)
                .is_some_and(|length| self.accepts_length(length));
        }
        if self.divisor != before.divisor
            || self.comparison != before.comparison
            || self.limit != before.limit
        {
            return false;
        }
        match self.divisor {
            Some(divisor) => added.is_multiple_of(divisor.get()),
            None => {
                added == 0
                    || matches!(
                        self.comparison,
                        RuntimeLengthComparison::Greater | RuntimeLengthComparison::GreaterOrEqual
                    )
            }
        }
    }

    pub(crate) fn validate_all(
        invariants: &[Self],
        record: RuntimeNominalRecordView<'_>,
        mut charge: impl FnMut() -> Result<(), RuntimeSchemaError>,
    ) -> Result<(), RuntimeSchemaError> {
        for invariant in invariants {
            charge()?;
            let field = invariant.field();
            let ordinal = usize::try_from(field.zero_based())
                .map_err(|_| RuntimeSchemaError::SchemaEncodingOverflow)?;
            let value =
                record
                    .fields()
                    .get(ordinal)
                    .ok_or_else(|| RuntimeSchemaError::RecordField {
                        path: "$".to_owned(),
                        ordinal,
                    })?;
            invariant.validate_field(value)?;
        }
        Ok(())
    }

    pub(crate) fn validate_field(
        self,
        value: RuntimeValueView<'_>,
    ) -> Result<(), RuntimeSchemaError> {
        let field = self.field();
        let RuntimeValueView::Sequence(sequence) = value else {
            return Err(RuntimeSchemaError::Type {
                path: format!("$.{field}"),
                expected: "sequence",
                actual: value.type_name(),
            });
        };
        let actual = sequence.len()?;
        let length =
            u64::try_from(actual).map_err(|_| RuntimeSchemaError::SchemaEncodingOverflow)?;
        if !self.accepts_length(length) {
            return Err(RuntimeSchemaError::RecordLengthInvariant {
                path: "$".to_owned(),
                field,
                actual,
            });
        }
        Ok(())
    }
}
