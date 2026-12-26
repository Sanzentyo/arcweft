//! Exact IEEE storage projection for dense float sequence serde.

macro_rules! float_storage {
    ($module:ident, $scalar:ty, $bits:ty) => {
        pub(crate) mod $module {
            use crate::value::DenseSeqStorage;
            use serde::de::Error as _;
            use serde::ser::{SerializeSeq, SerializeStruct};
            use serde::{Deserialize, Deserializer, Serialize, Serializer};

            struct Bits<'a>(&'a [$scalar]);

            impl Serialize for Bits<'_> {
                fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                    let mut sequence = serializer.serialize_seq(Some(self.0.len()))?;
                    for value in self.0 {
                        sequence.serialize_element(&value.to_bits())?;
                    }
                    sequence.end()
                }
            }

            pub(crate) fn serialize<S: Serializer>(
                storage: &DenseSeqStorage<$scalar>,
                serializer: S,
            ) -> Result<S::Ok, S::Error> {
                let mut image = serializer.serialize_struct("DenseSeqStorage", 1)?;
                image.serialize_field("values", &Bits(storage.as_slice()))?;
                image.end()
            }

            pub(crate) fn deserialize<'de, D: Deserializer<'de>>(
                deserializer: D,
            ) -> Result<DenseSeqStorage<$scalar>, D::Error> {
                #[derive(Deserialize)]
                #[serde(deny_unknown_fields)]
                struct Wire {
                    values: Vec<$bits>,
                }
                let wire = Wire::deserialize(deserializer)?;
                let mut values = Vec::new();
                values
                    .try_reserve_exact(wire.values.len())
                    .map_err(D::Error::custom)?;
                values.extend(wire.values.into_iter().map(<$scalar>::from_bits));
                Ok(DenseSeqStorage::new(values))
            }
        }
    };
}

float_storage!(width16, crate::value::F16, u16);
float_storage!(bfloat16, crate::value::BF16, u16);
float_storage!(width32, f32, u32);
float_storage!(width64, f64, u64);

// Use the same byte array as F128 itself. A JSON value tree cannot
// hold every u128, and a floating intermediary would lose payload bits.
pub(crate) mod quad_bits {
    use crate::value::F128;
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    pub(crate) fn serialize<S: Serializer>(bits: &u128, serializer: S) -> Result<S::Ok, S::Error> {
        F128::from_bits(*bits).serialize(serializer)
    }

    pub(crate) fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<u128, D::Error> {
        F128::deserialize(deserializer).map(F128::to_bits)
    }

    pub(crate) mod elements {
        use super::{Deserialize, Deserializer, F128, Serializer};

        pub(crate) fn serialize<S: Serializer>(
            bits: &[u128],
            serializer: S,
        ) -> Result<S::Ok, S::Error> {
            serializer.collect_seq(bits.iter().copied().map(F128::from_bits))
        }

        pub(crate) fn deserialize<'de, D: Deserializer<'de>>(
            deserializer: D,
        ) -> Result<Vec<u128>, D::Error> {
            let values = Vec::<F128>::deserialize(deserializer)?;
            Ok(values.into_iter().map(F128::to_bits).collect())
        }
    }
}
