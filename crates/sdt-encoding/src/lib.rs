//! SDT Manchester Encoding
//!
//! Bit mapping:
//! 0 -> 01
//! 1 -> 10
//!
//! Bits are processed MSB-first.

use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EncodingError {
    InvalidLength,
    InvalidSymbol,
}

impl fmt::Display for EncodingError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidLength => write!(f, "Invalid Manchester data length"),
            Self::InvalidSymbol => write!(f, "Invalid Manchester symbol"),
        }
    }
}

impl std::error::Error for EncodingError {}

/// Encode bytes using Manchester coding.
///
/// Each original bit becomes two encoded bits.
/// Output size is exactly twice the input size.
pub fn encode(input: &[u8]) -> Vec<u8> {
    let mut output = vec![0u8; input.len() * 2];

    for (byte_index, &byte) in input.iter().enumerate() {
        for bit_index in 0..8 {
            let bit = (byte >> (7 - bit_index)) & 1;

            let (first, second) = if bit == 0 { (0, 1) } else { (1, 0) };

            let symbol_index = byte_index * 8 + bit_index;

            set_bit(&mut output, symbol_index * 2, first);
            set_bit(&mut output, symbol_index * 2 + 1, second);
        }
    }

    output
}

/// Decode Manchester-coded bytes.
pub fn decode(input: &[u8]) -> Result<Vec<u8>, EncodingError> {
    if !input.len().is_multiple_of(2) {
        return Err(EncodingError::InvalidLength);
    }

    let symbol_count = input.len() * 4;
    let mut output = vec![0u8; symbol_count / 8];

    for symbol_index in 0..symbol_count {
        let first = get_bit(input, symbol_index * 2);
        let second = get_bit(input, symbol_index * 2 + 1);

        let bit = match (first, second) {
            (0, 1) => 0,
            (1, 0) => 1,
            _ => return Err(EncodingError::InvalidSymbol),
        };

        set_bit(&mut output, symbol_index, bit);
    }

    Ok(output)
}

fn set_bit(data: &mut [u8], position: usize, bit: u8) {
    if bit != 0 {
        data[position / 8] |= 1 << (7 - position % 8);
    }
}

fn get_bit(data: &[u8], position: usize) -> u8 {
    (data[position / 8] >> (7 - position % 8)) & 1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encoding_decoding_roundtrip() {
        let original = b"SDT Secure Transmission";

        let encoded = encode(original);
        let decoded = decode(&encoded).unwrap();

        assert_eq!(decoded, original);
    }

    #[test]
    fn output_is_twice_input_size() {
        let original = [0xAA, 0x55];

        let encoded = encode(&original);

        assert_eq!(encoded.len(), original.len() * 2);
    }

    #[test]
    fn rejects_invalid_symbols() {
        // 00 is not a valid Manchester symbol.
        let invalid = [0x00, 0x00];

        assert_eq!(decode(&invalid), Err(EncodingError::InvalidSymbol));
    }

    #[test]
    fn handles_empty_data() {
        let encoded = encode(&[]);
        let decoded = decode(&encoded).unwrap();

        assert!(decoded.is_empty());
    }

    #[test]
    fn handles_all_zero_and_all_one() {
        let original = [0x00, 0xFF];

        let encoded = encode(&original);
        let decoded = decode(&encoded).unwrap();

        assert_eq!(decoded, original);
    }
}
