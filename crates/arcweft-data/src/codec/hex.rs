//! Canonical byte strings shared by the text codecs. Each byte occupies
//! exactly two ASCII digits. The surrounding codec owns its input limits.

use crate::{DataError, DataErrorKind, Result};

/// Encode bytes as lowercase hexadecimal, with no prefix or separators.
pub fn encode(bytes: &[u8]) -> Result<String> {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let length = bytes
        .len()
        .checked_mul(2)
        .ok_or_else(|| DataError::limit("hex byte string length overflow"))?;
    let mut output = String::new();
    output
        .try_reserve_exact(length)
        .map_err(|error| DataError::limit(format!("hex output allocation failed: {error}")))?;
    for &byte in bytes {
        output.push(char::from(DIGITS[usize::from(byte >> 4)]));
        output.push(char::from(DIGITS[usize::from(byte & 15)]));
    }
    Ok(output)
}

/// Decode upper- or lowercase hexadecimal. A sign is never a digit.
pub fn decode(value: &str) -> Result<Vec<u8>> {
    let (pairs, []) = value.as_bytes().as_chunks::<2>() else {
        return Err(DataError::new(
            DataErrorKind::InvalidEncoding,
            "hex byte string has odd length",
        ));
    };
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(pairs.len())
        .map_err(|error| DataError::limit(format!("hex input allocation failed: {error}")))?;
    for &[high, low] in pairs {
        bytes.push((digit(high)? << 4) | digit(low)?);
    }
    Ok(bytes)
}

fn digit(byte: u8) -> Result<u8> {
    match byte {
        b'0'..=b'9' => Ok(byte - b'0'),
        b'a'..=b'f' => Ok(byte - b'a' + 10),
        b'A'..=b'F' => Ok(byte - b'A' + 10),
        _ => Err(DataError::new(
            DataErrorKind::InvalidEncoding,
            "expected a hexadecimal digit",
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_uses_two_ascii_digits_per_byte() {
        let bytes = (0..=u8::MAX).collect::<Vec<_>>();
        let encoded = encode(&bytes).unwrap();
        assert_eq!(encoded.len(), bytes.len() * 2);
        assert!(encoded.starts_with("000102"));
        assert!(encoded.ends_with("fdfeff"));
        assert_eq!(decode(&encoded).unwrap(), bytes);
        assert_eq!(decode(&encoded.to_uppercase()).unwrap(), bytes);
        assert_eq!(decode("").unwrap(), Vec::<u8>::new());
        for invalid in ["0", "000", "+1", "00+f", " 1", "ab:0", "ff0g", "é", "００"] {
            assert_eq!(
                decode(invalid).unwrap_err().kind(),
                &DataErrorKind::InvalidEncoding,
                "{invalid}"
            );
        }
    }
}
