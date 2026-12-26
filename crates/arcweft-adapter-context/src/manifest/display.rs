//! Canonical Arcweft spellings for adapter metadata and editor presentation.
use std::fmt;

use super::AdapterTypeKind;
use arcweft_manifest_model::RuntimeDenseNumericType;

// Keep the source vocabulary bidirectional. Dense types have their own
// catalog, including the element format and layout.
macro_rules! primitive_spellings {
    ($($variant:ident => $name:literal),+ $(,)?) => {
        impl AdapterTypeKind {
            /// Resolves a canonical Arcweft primitive or dense numeric name.
            pub fn primitive_name(name: &str) -> Option<Self> {
                match name {
                    $($name => Some(Self::$variant),)+
                    _ => RuntimeDenseNumericType::from_source_label(name).map(|ty| Self::DenseNumeric { ty }),
                }
            }

            /// Source spelling for an atomic type, excluding nominal references.
            #[must_use]
            pub fn primitive_label(&self) -> Option<&'static str> {
                match self {
                    $(Self::$variant => Some($name),)+
                    Self::DenseNumeric { ty } => Some(ty.source_label()),
                    Self::Vec { .. } | Self::Seq { .. } | Self::Option { .. }
                    | Self::Result { .. } | Self::Tuple { .. } | Self::Need { .. }
                    | Self::Nominal { .. } => None,
                }
            }
        }
    };
}

primitive_spellings! {
    Unit => "Unit",
    Never => "Never",
    Bool => "bool",
    I8 => "i8",
    I16 => "i16",
    I32 => "i32",
    I64 => "i64",
    I128 => "i128",
    ISize => "isize",
    U8 => "u8",
    U16 => "u16",
    U32 => "u32",
    U64 => "u64",
    U128 => "u128",
    USize => "usize",
    F16 => "f16",
    BF16 => "bf16",
    F128 => "f128",
    F32 => "f32",
    F64 => "f64",
    String => "String",
    Char => "char",
    Bytes => "Bytes",
}

impl fmt::Display for AdapterTypeKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Vec { item } => write!(f, "Vec<{item}>"),
            Self::Seq { item } => write!(f, "Seq<{item}>"),
            Self::Option { item } => write!(f, "Option<{item}>"),
            Self::Result { ok, error } => write!(f, "Result<{ok}, {error}>"),
            Self::Need { item } => write!(f, "Need<{item}>"),
            Self::Tuple { items } => write_types(f, "(", items, ")"),
            Self::Nominal { nominal } => {
                write!(f, "{}", nominal.path().source_label())?;
                if nominal.arguments().is_empty() {
                    Ok(())
                } else {
                    write_types(f, "<", nominal.arguments(), ">")
                }
            }
            primitive => f.write_str(
                primitive
                    .primitive_label()
                    .expect("structured types handled above"),
            ),
        }
    }
}

fn write_types(
    f: &mut fmt::Formatter<'_>,
    open: &str,
    items: &[AdapterTypeKind],
    close: &str,
) -> fmt::Result {
    f.write_str(open)?;
    for (index, item) in items.iter().enumerate() {
        if index != 0 {
            f.write_str(", ")?;
        }
        write!(f, "{item}")?;
    }
    f.write_str(close)
}
