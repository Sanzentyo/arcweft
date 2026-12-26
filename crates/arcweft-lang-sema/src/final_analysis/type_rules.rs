//! Pure type rules shared by final analysis and publication validation.

use arcweft_lang_hir::leaf::{HirBigUint, HirIntegerSuffix};

use super::TypeKind;
use crate::types::TypeEffectDomain;

pub(super) fn integer_suffix_type<E: TypeEffectDomain>(
    suffix: Option<HirIntegerSuffix>,
) -> Option<TypeKind<E>> {
    Some(match suffix? {
        HirIntegerSuffix::I8 => TypeKind::I8,
        HirIntegerSuffix::I16 => TypeKind::I16,
        HirIntegerSuffix::I32 => TypeKind::I32,
        HirIntegerSuffix::I64 => TypeKind::I64,
        HirIntegerSuffix::I128 => TypeKind::I128,
        HirIntegerSuffix::ISize => TypeKind::ISize,
        HirIntegerSuffix::U8 => TypeKind::U8,
        HirIntegerSuffix::U16 => TypeKind::U16,
        HirIntegerSuffix::U32 => TypeKind::U32,
        HirIntegerSuffix::U64 => TypeKind::U64,
        HirIntegerSuffix::U128 => TypeKind::U128,
        HirIntegerSuffix::USize => TypeKind::USize,
    })
}

/// An integer after sign and destination width have been checked together.
/// This is the executable value even when the positive magnitude of a signed
/// minimum could not itself be represented at the destination width.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum CheckedInteger {
    Signed(arcweft_core::value::RuntimeInt),
    Unsigned(arcweft_core::value::RuntimeUInt),
}

impl CheckedInteger {
    pub fn nonnegative<E: TypeEffectDomain>(
        magnitude: &HirBigUint,
        ty: &TypeKind<E>,
    ) -> Option<Self> {
        Self::from_magnitude(magnitude, ty, false)
    }

    pub(super) fn from_magnitude<E: TypeEffectDomain>(
        magnitude: &HirBigUint,
        ty: &TypeKind<E>,
        negated: bool,
    ) -> Option<Self> {
        use arcweft_core::value::{
            RuntimeInt, RuntimeSignedIntWidth as Signed, RuntimeUInt,
            RuntimeUnsignedIntWidth as Unsigned,
        };
        let value = magnitude.to_u128()?;
        let signed = |width| {
            let integer = if negated {
                0_i128.checked_sub_unsigned(value)?
            } else {
                i128::try_from(value).ok()?
            };
            RuntimeInt::from_i128(width, integer).map(Self::Signed)
        };
        let unsigned = |width| {
            if negated {
                return None;
            }
            RuntimeUInt::from_u128(width, value).map(Self::Unsigned)
        };
        match ty {
            TypeKind::I8 => signed(Signed::I8),
            TypeKind::I16 => signed(Signed::I16),
            TypeKind::I32 => signed(Signed::I32),
            TypeKind::I64 => signed(Signed::I64),
            TypeKind::I128 => signed(Signed::I128),
            TypeKind::ISize => signed(Signed::ISize),
            TypeKind::U8 => unsigned(Unsigned::U8),
            TypeKind::U16 => unsigned(Unsigned::U16),
            TypeKind::U32 => unsigned(Unsigned::U32),
            TypeKind::U64 => unsigned(Unsigned::U64),
            TypeKind::U128 => unsigned(Unsigned::U128),
            TypeKind::USize => unsigned(Unsigned::USize),
            _ => None,
        }
    }
}

impl From<CheckedInteger> for arcweft_core::value::RuntimeValue {
    fn from(value: CheckedInteger) -> Self {
        match value {
            CheckedInteger::Signed(value) => Self::Int(value),
            CheckedInteger::Unsigned(value) => Self::UInt(value),
        }
    }
}

/// Selects the semantic type of one physically-addressed compact numeric
/// element. The sequence's authored common suffix wins, followed by an exact
/// integer expectation, then the deterministic `I64` fallback.
pub(super) fn compact_numeric_element_type<E: TypeEffectDomain>(
    common_suffix: Option<HirIntegerSuffix>,
    expected: Option<&TypeKind<E>>,
) -> TypeKind<E> {
    integer_suffix_type(common_suffix)
        .or_else(|| expected.filter(|ty| ty.is_integer()).cloned())
        .unwrap_or(TypeKind::I64)
}
