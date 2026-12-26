//! Canonical serde representation for saved maps, including structured keys.
//! Validate the count and key before deserializing any owned value in the row.

use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, marker::PhantomData};

pub(crate) fn serialize<K: Serialize, V: Serialize, S: serde::Serializer>(
    rows: &BTreeMap<K, V>,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    serializer.collect_seq(rows)
}

pub(crate) fn deserialize<
    'de,
    K: Deserialize<'de> + Ord,
    V: Deserialize<'de>,
    D: serde::Deserializer<'de>,
>(
    deserializer: D,
) -> Result<BTreeMap<K, V>, D::Error> {
    struct Rows<K, V>(PhantomData<(K, V)>);
    struct Row<'map, K, V>(&'map mut BTreeMap<K, V>);
    impl<'de, K: Deserialize<'de> + Ord, V: Deserialize<'de>> serde::de::Visitor<'de> for Rows<K, V> {
        type Value = BTreeMap<K, V>;
        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("unique map entries in strictly increasing key order")
        }
        fn visit_seq<A: serde::de::SeqAccess<'de>>(
            self,
            mut rows: A,
        ) -> Result<Self::Value, A::Error> {
            let mut entries = BTreeMap::new();
            while rows.next_element_seed(Row(&mut entries))?.is_some() {}
            Ok(entries)
        }
    }
    impl<'de, K: Deserialize<'de> + Ord, V: Deserialize<'de>> serde::de::DeserializeSeed<'de>
        for Row<'_, K, V>
    {
        type Value = ();
        fn deserialize<D: serde::Deserializer<'de>>(self, deserializer: D) -> Result<(), D::Error> {
            deserializer.deserialize_tuple(2, self)
        }
    }
    impl<'de, K: Deserialize<'de> + Ord, V: Deserialize<'de>> serde::de::Visitor<'de>
        for Row<'_, K, V>
    {
        type Value = ();
        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("a key followed by its value")
        }
        fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut fields: A) -> Result<(), A::Error> {
            if !crate::entry::RuntimeSchemaLimits::engine_default()
                .permits_sequence_items(self.0.len() + 1)
            {
                return Err(serde::de::Error::custom("too many saved map entries"));
            }
            let key = fields
                .next_element()?
                .ok_or_else(|| serde::de::Error::invalid_length(0, &self))?;
            if self
                .0
                .last_key_value()
                .is_some_and(|(last, _)| last >= &key)
            {
                return Err(serde::de::Error::custom(
                    "saved map keys must be strictly increasing",
                ));
            }
            let value = fields
                .next_element()?
                .ok_or_else(|| serde::de::Error::invalid_length(1, &self))?;
            if fields.next_element::<serde::de::IgnoredAny>()?.is_some() {
                return Err(serde::de::Error::invalid_length(3, &self));
            }
            self.0.insert(key, value);
            Ok(())
        }
    }
    deserializer.deserialize_seq(Rows(PhantomData))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug, Deserialize, PartialEq, Serialize)]
    struct Stored(#[serde(with = "super")] BTreeMap<u32, bool>);

    #[test]
    fn rows_are_canonical_and_require_exactly_one_key_and_value() {
        let saved = Stored(BTreeMap::from([(2, false), (1, true)]));
        let wire = serde_json::to_value(&saved).unwrap();
        assert_eq!(wire, serde_json::json!([[1, true], [2, false]]));
        assert_eq!(serde_json::from_value::<Stored>(wire).unwrap(), saved);
        for wire in [
            serde_json::json!([[1, true], [1, false]]),
            serde_json::json!([[2, true], [1, false]]),
            serde_json::json!([[]]),
            serde_json::json!([[1]]),
            serde_json::json!([[1, true, false]]),
        ] {
            assert!(
                serde_json::from_value::<Stored>(wire)
                    .unwrap_err()
                    .is_data()
            );
        }
    }

    #[test]
    fn invalid_keys_are_rejected_before_the_value_is_read() {
        // After a valid key the truncated value is visible to the decoder.
        assert!(
            serde_json::from_str::<Stored>("[[2,true],[3,")
                .unwrap_err()
                .is_eof()
        );
        for wire in ["[[2,true],[2,", "[[2,true],[1,"] {
            assert!(serde_json::from_str::<Stored>(wire).unwrap_err().is_data());
        }
    }

    #[test]
    fn the_sequence_limit_is_inclusive_and_checked_before_an_extra_body() {
        use std::fmt::Write as _;

        let maximum = crate::entry::RuntimeSchemaLimits::engine_default().max_sequence_items;
        let saved = Stored((0..maximum).map(|k| (k, true)).collect());
        let mut wire = serde_json::to_string(&saved).unwrap();
        assert_eq!(serde_json::from_str::<Stored>(&wire).unwrap(), saved);
        assert_eq!(wire.pop(), Some(']'));
        write!(wire, ",[{maximum},").unwrap();
        assert!(serde_json::from_str::<Stored>(&wire).unwrap_err().is_data());
    }
}
