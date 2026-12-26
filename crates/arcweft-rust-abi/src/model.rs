use crate::identity::{
    ArcweftRustPackageId, ArcweftRustTypeParameterIndex, ArcweftRustTypeParameterName,
    ArcweftRustTypePath,
};
use serde::{Deserialize, Deserializer, Serialize};

/// Current Rust ABI metadata schema version.
pub const ARCWEFT_RUST_ABI_SCHEMA_VERSION: u32 = 1;

/// Package-level metadata consumed by Arcweft registration and tooling.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct ArcweftRustManifest {
    pub schema_version: u32,
    pub package: ArcweftRustPackage,
    #[serde(default)]
    pub types: Vec<ArcweftRustTypeDecl>,
    #[serde(default)]
    pub functions: Vec<ArcweftRustFunction>,
}

/// Builder for deterministic Rust ABI manifests.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ArcweftRustManifestBuilder {
    pub(crate) manifest: ArcweftRustManifest,
}

/// Provenance for one Rust package that publishes Arcweft metadata.
#[derive(Clone, Debug, Deserialize, Eq, Hash, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ArcweftRustPackage {
    pub id: ArcweftRustPackageId,
    pub version: String,
    #[serde(default)]
    pub metadata_hash: Option<String>,
}

/// A Rust function exported into Arcweft's callable value space.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ArcweftRustFunction {
    pub name: String,
    pub rust_path: String,
    #[serde(default)]
    pub params: Vec<ArcweftRustParam>,
    pub return_type: ArcweftRustTypeRef,
    #[serde(default)]
    pub purity: ArcweftRustPurity,
    #[serde(default)]
    pub effects: Vec<String>,
    /// Semantic role proved by the Rust metadata producer. A default
    /// constructor calls the declared result type's actual `Default` method.
    #[serde(default)]
    pub role: ArcweftRustCallableRole,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, Hash, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ArcweftRustCallableRole {
    #[default]
    Function,
    DefaultConstructor,
}

/// One exported function parameter.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ArcweftRustParam {
    pub name: String,
    pub ty: ArcweftRustTypeRef,
}

/// Purity/effect class for a Rust export.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, Hash, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ArcweftRustPurity {
    #[default]
    External,
    Pure,
    Task,
}

/// One generic type parameter owned by an exported Rust ADT.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ArcweftRustTypeParameter {
    pub index: ArcweftRustTypeParameterIndex,
    pub name: ArcweftRustTypeParameterName,
}

/// A Rust struct, enum, or newtype exported as an Arcweft nominal declaration.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ArcweftRustTypeDecl {
    pub path: ArcweftRustTypePath,
    pub rust_path: String,
    #[serde(default)]
    pub parameters: Vec<ArcweftRustTypeParameter>,
    pub kind: ArcweftRustTypeKind,
    /// Absent means the standard unannotated Rust data policy. Derives emit
    /// the complete resolved policy after applying source attributes.
    #[serde(default)]
    pub data_policy: Option<crate::codec::ArcweftRustDataTypePolicy>,
}

/// Shape of an exported Rust ADT.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ArcweftRustTypeKind {
    Struct { shape: ArcweftRustStructShape },
    Enum { variants: Vec<ArcweftRustVariant> },
    Newtype { inner: ArcweftRustTypeRef },
}

/// Unit, tuple, or named-field shape of an exported Rust struct.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ArcweftRustStructShape {
    Unit,
    Tuple { fields: Vec<ArcweftRustTypeRef> },
    Record { fields: Vec<ArcweftRustField> },
}

/// One exported record field.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ArcweftRustField {
    pub name: String,
    pub ty: ArcweftRustTypeRef,
    /// The declaration requests a producer; registration must supply its
    /// exact pure, nullary callable. Metadata collection never executes it.
    #[serde(default)]
    pub default: Option<ArcweftRustFieldDefault>,
    #[serde(default)]
    pub skip: bool,
    #[serde(default)]
    pub wire_name: Option<String>,
    #[serde(default)]
    pub bytes_format: Option<crate::codec::ArcweftRustBytesFormat>,
}

/// Source default semantics before joining a registered Rust callable.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ArcweftRustFieldDefault {
    Trait,
    Function { rust_path: String },
}

/// One exported enum variant.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ArcweftRustVariant {
    pub name: String,
    pub payload: ArcweftRustVariantPayload,
    #[serde(default)]
    pub wire_name: Option<String>,
    #[serde(default, with = "crate::codec::discriminant")]
    pub discriminant: Option<i128>,
}

/// Unit, tuple, or named-field payload of an exported Rust enum variant.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ArcweftRustVariantPayload {
    Unit,
    Tuple { fields: Vec<ArcweftRustTypeRef> },
    Record { fields: Vec<ArcweftRustField> },
}

/// Arcweft type metadata generated from a Rust type.
#[derive(Clone, Debug, Eq, Hash, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ArcweftRustTypeRef {
    Unit,
    Bool,
    I8,
    I16,
    I32,
    I64,
    I128,
    ISize,
    U8,
    U16,
    U32,
    U64,
    U128,
    USize,
    F16,
    #[serde(rename = "bf16")]
    BF16,
    F128,
    F32,
    F64,
    String,
    Char,
    Bytes,
    Vec {
        item: Box<ArcweftRustTypeRef>,
    },
    Seq {
        item: Box<ArcweftRustTypeRef>,
    },
    Option {
        item: Box<ArcweftRustTypeRef>,
    },
    Result {
        ok: Box<ArcweftRustTypeRef>,
        error: Box<ArcweftRustTypeRef>,
    },
    Tuple {
        items: Vec<ArcweftRustTypeRef>,
    },
    Nominal {
        package: ArcweftRustPackageId,
        path: ArcweftRustTypePath,
        #[serde(default)]
        arguments: Vec<ArcweftRustTypeRef>,
    },
    TypeParameter {
        index: ArcweftRustTypeParameterIndex,
    },
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum ArcweftRustStructShapeWire {
    Unit {},
    Tuple { fields: Vec<ArcweftRustTypeRef> },
    Record { fields: Vec<ArcweftRustField> },
}

impl<'de> Deserialize<'de> for ArcweftRustStructShape {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        Ok(
            match ArcweftRustStructShapeWire::deserialize(deserializer)? {
                ArcweftRustStructShapeWire::Unit {} => Self::Unit,
                ArcweftRustStructShapeWire::Tuple { fields } => Self::Tuple { fields },
                ArcweftRustStructShapeWire::Record { fields } => Self::Record { fields },
            },
        )
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum ArcweftRustVariantPayloadWire {
    Unit {},
    Tuple { fields: Vec<ArcweftRustTypeRef> },
    Record { fields: Vec<ArcweftRustField> },
}

impl<'de> Deserialize<'de> for ArcweftRustVariantPayload {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        Ok(
            match ArcweftRustVariantPayloadWire::deserialize(deserializer)? {
                ArcweftRustVariantPayloadWire::Unit {} => Self::Unit,
                ArcweftRustVariantPayloadWire::Tuple { fields } => Self::Tuple { fields },
                ArcweftRustVariantPayloadWire::Record { fields } => Self::Record { fields },
            },
        )
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum ArcweftRustTypeRefWire {
    Unit {},
    Bool {},
    I8 {},
    I16 {},
    I32 {},
    I64 {},
    I128 {},
    ISize {},
    U8 {},
    U16 {},
    U32 {},
    U64 {},
    U128 {},
    USize {},
    F16 {},
    #[serde(rename = "bf16")]
    BF16 {},
    F128 {},
    F32 {},
    F64 {},
    String {},
    Char {},
    Bytes {},
    Vec {
        item: Box<ArcweftRustTypeRef>,
    },
    Seq {
        item: Box<ArcweftRustTypeRef>,
    },
    Option {
        item: Box<ArcweftRustTypeRef>,
    },
    Result {
        ok: Box<ArcweftRustTypeRef>,
        error: Box<ArcweftRustTypeRef>,
    },
    Tuple {
        items: Vec<ArcweftRustTypeRef>,
    },
    Nominal {
        package: ArcweftRustPackageId,
        path: ArcweftRustTypePath,
        #[serde(default)]
        arguments: Vec<ArcweftRustTypeRef>,
    },
    TypeParameter {
        index: ArcweftRustTypeParameterIndex,
    },
}

impl<'de> Deserialize<'de> for ArcweftRustTypeRef {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        Ok(match ArcweftRustTypeRefWire::deserialize(deserializer)? {
            ArcweftRustTypeRefWire::Unit {} => Self::Unit,
            ArcweftRustTypeRefWire::Bool {} => Self::Bool,
            ArcweftRustTypeRefWire::I8 {} => Self::I8,
            ArcweftRustTypeRefWire::I16 {} => Self::I16,
            ArcweftRustTypeRefWire::I32 {} => Self::I32,
            ArcweftRustTypeRefWire::I64 {} => Self::I64,
            ArcweftRustTypeRefWire::I128 {} => Self::I128,
            ArcweftRustTypeRefWire::ISize {} => Self::ISize,
            ArcweftRustTypeRefWire::U8 {} => Self::U8,
            ArcweftRustTypeRefWire::U16 {} => Self::U16,
            ArcweftRustTypeRefWire::U32 {} => Self::U32,
            ArcweftRustTypeRefWire::U64 {} => Self::U64,
            ArcweftRustTypeRefWire::U128 {} => Self::U128,
            ArcweftRustTypeRefWire::USize {} => Self::USize,
            ArcweftRustTypeRefWire::F16 {} => Self::F16,
            ArcweftRustTypeRefWire::BF16 {} => Self::BF16,
            ArcweftRustTypeRefWire::F128 {} => Self::F128,
            ArcweftRustTypeRefWire::F32 {} => Self::F32,
            ArcweftRustTypeRefWire::F64 {} => Self::F64,
            ArcweftRustTypeRefWire::String {} => Self::String,
            ArcweftRustTypeRefWire::Char {} => Self::Char,
            ArcweftRustTypeRefWire::Bytes {} => Self::Bytes,
            ArcweftRustTypeRefWire::Vec { item } => Self::Vec { item },
            ArcweftRustTypeRefWire::Seq { item } => Self::Seq { item },
            ArcweftRustTypeRefWire::Option { item } => Self::Option { item },
            ArcweftRustTypeRefWire::Result { ok, error } => Self::Result { ok, error },
            ArcweftRustTypeRefWire::Tuple { items } => Self::Tuple { items },
            ArcweftRustTypeRefWire::Nominal {
                package,
                path,
                arguments,
            } => Self::Nominal {
                package,
                path,
                arguments,
            },
            ArcweftRustTypeRefWire::TypeParameter { index } => Self::TypeParameter { index },
        })
    }
}

/// Trait implemented by `#[derive(ArcweftType)]`.
pub trait ArcweftTypeMetadata {
    /// Returns the exported ADT declaration for this Rust type.
    fn arcweft_type_decl() -> ArcweftRustTypeDecl;
}

/// Trait used by export macros to lower Rust types into Arcweft metadata.
pub trait ArcweftType {
    /// Returns the exact Arcweft type reference for this Rust type.
    fn arcweft_type_ref() -> ArcweftRustTypeRef;
}

macro_rules! impl_primitive_type {
    ($ty:ty, $variant:expr) => {
        impl ArcweftType for $ty {
            fn arcweft_type_ref() -> ArcweftRustTypeRef {
                $variant
            }
        }
    };
}

impl_primitive_type!((), ArcweftRustTypeRef::Unit);
impl_primitive_type!(bool, ArcweftRustTypeRef::Bool);
impl_primitive_type!(i8, ArcweftRustTypeRef::I8);
impl_primitive_type!(i16, ArcweftRustTypeRef::I16);
impl_primitive_type!(i32, ArcweftRustTypeRef::I32);
impl_primitive_type!(i64, ArcweftRustTypeRef::I64);
impl_primitive_type!(i128, ArcweftRustTypeRef::I128);
impl_primitive_type!(isize, ArcweftRustTypeRef::ISize);
impl_primitive_type!(u8, ArcweftRustTypeRef::U8);
impl_primitive_type!(u16, ArcweftRustTypeRef::U16);
impl_primitive_type!(u32, ArcweftRustTypeRef::U32);
impl_primitive_type!(u64, ArcweftRustTypeRef::U64);
impl_primitive_type!(u128, ArcweftRustTypeRef::U128);
impl_primitive_type!(usize, ArcweftRustTypeRef::USize);
impl_primitive_type!(arcweft_data::F16, ArcweftRustTypeRef::F16);
impl_primitive_type!(arcweft_data::BF16, ArcweftRustTypeRef::BF16);
impl_primitive_type!(arcweft_data::F128, ArcweftRustTypeRef::F128);
impl_primitive_type!(f32, ArcweftRustTypeRef::F32);
impl_primitive_type!(f64, ArcweftRustTypeRef::F64);
impl_primitive_type!(char, ArcweftRustTypeRef::Char);
impl_primitive_type!(arcweft_data::Bytes, ArcweftRustTypeRef::Bytes);

impl ArcweftType for String {
    fn arcweft_type_ref() -> ArcweftRustTypeRef {
        ArcweftRustTypeRef::String
    }
}

impl ArcweftType for str {
    fn arcweft_type_ref() -> ArcweftRustTypeRef {
        ArcweftRustTypeRef::String
    }
}

impl<T: ArcweftType> ArcweftType for Vec<T> {
    fn arcweft_type_ref() -> ArcweftRustTypeRef {
        ArcweftRustTypeRef::Vec {
            item: Box::new(T::arcweft_type_ref()),
        }
    }
}

impl<T: ArcweftType> ArcweftType for Option<T> {
    fn arcweft_type_ref() -> ArcweftRustTypeRef {
        ArcweftRustTypeRef::Option {
            item: Box::new(T::arcweft_type_ref()),
        }
    }
}

impl<T: ArcweftType, E: ArcweftType> ArcweftType for Result<T, E> {
    fn arcweft_type_ref() -> ArcweftRustTypeRef {
        ArcweftRustTypeRef::Result {
            ok: Box::new(T::arcweft_type_ref()),
            error: Box::new(E::arcweft_type_ref()),
        }
    }
}

macro_rules! impl_tuple_type {
    ($($name:ident),+ $(,)?) => {
        impl<$($name: ArcweftType),+> ArcweftType for ($($name,)+) {
            fn arcweft_type_ref() -> ArcweftRustTypeRef {
                ArcweftRustTypeRef::Tuple {
                    items: vec![$($name::arcweft_type_ref()),+],
                }
            }
        }
    };
}

impl_tuple_type!(A);
impl_tuple_type!(A, B);
impl_tuple_type!(A, B, C);
impl_tuple_type!(A, B, C, D);
impl_tuple_type!(A, B, C, D, E);
impl_tuple_type!(A, B, C, D, E, F);
impl_tuple_type!(A, B, C, D, E, F, G);
impl_tuple_type!(A, B, C, D, E, F, G, H);
