//! Mieru's `traffic-pattern` option: Base64 of the protobuf message TrafficPattern (PHP Irboard:
//! MieruTrafficPattern.php). Mieru looks at it when a client loads its profile, and refuses the profile for a bad one.

use base64::prelude::{BASE64_STANDARD, Engine as _};
use std::collections::BTreeMap;

/// Fields of a message that are messages themselves: where they are, and what they are for.
const TCP_FRAGMENT: u64 = 3;
const NONCE: u64 = 4;
const PADDING: u64 = 5;
const LOW_ENTROPY: u64 = 6;
/// The nonce pattern's list of texts.
const HEX_STRINGS: u64 = 5;

/// The integers of a message under their paths, and the texts of its one list of them.
#[derive(Default)]
struct Pattern {
    numbers: BTreeMap<(u64, u64), i32>,
    hex_strings: Vec<String>,
}

/// Whether Mieru takes the pattern: it can be read, and every number is one it allows.
pub fn is_traffic_pattern(encoded: &str) -> bool {
    BASE64_STANDARD
        .decode(encoded.replace(['\r', '\n'], ""))
        .ok()
        .and_then(|bytes| read(&bytes))
        .is_some_and(|pattern| pattern.is_valid())
}

impl Pattern {
    fn is_valid(&self) -> bool {
        let number = |message, field| self.numbers.get(&(message, field)).copied();
        let within = |message, field, most| number(message, field).is_none_or(|n| (0..=most).contains(&n));
        let nonce = (number(NONCE, 3), number(NONCE, 4));
        within(TCP_FRAGMENT, 2, 100)
            && within(NONCE, 3, 12)
            && within(NONCE, 4, 12)
            && !matches!(nonce, (Some(least), Some(most)) if least > most)
            && within(PADDING, 1, 255)
            && within(PADDING, 2, 255)
            && self.hex_strings.iter().all(|text| {
                text.len().is_multiple_of(2) && text.len() <= 24 && text.bytes().all(|b| b.is_ascii_hexdigit())
            })
            && within(LOW_ENTROPY, 1, 4)
            && number(LOW_ENTROPY, 2).is_none_or(|n| (0..=15).contains(&n) || (1..=240).contains(&n) && n % 16 == 0)
    }
}

fn read(bytes: &[u8]) -> Option<Pattern> {
    let mut pattern = Pattern::default();
    fields(bytes, |message, value| {
        if let (TCP_FRAGMENT | NONCE | PADDING | LOW_ENTROPY, Field::Bytes(inside)) = (message, value) {
            fields(inside, |field, value| {
                match value {
                    Field::Number(number) => _ = pattern.numbers.insert((message, field), number as i32),
                    Field::Bytes(text) if (message, field) == (NONCE, HEX_STRINGS) => {
                        pattern.hex_strings.push(std::str::from_utf8(text).ok()?.to_owned());
                    }
                    Field::Bytes(_) => {}
                }
                Some(())
            })?;
        }
        Some(())
    })?;
    Some(pattern)
}

enum Field<'a> {
    Number(u64),
    Bytes(&'a [u8]),
}

/// Hands every field to `each`; None when the encoding is broken or `each` says so.
fn fields<'a>(mut bytes: &'a [u8], mut each: impl FnMut(u64, Field<'a>) -> Option<()>) -> Option<()> {
    while !bytes.is_empty() {
        let tag = varint(&mut bytes)?;
        let number = tag >> 3;
        if !(1..=0x1fff_ffff).contains(&number) {
            return None;
        }
        match tag & 7 {
            0 => each(number, Field::Number(varint(&mut bytes)?))?,
            2 => {
                let length = usize::try_from(varint(&mut bytes)?).ok()?;
                each(number, Field::Bytes(bytes.split_off(..length)?))?;
            }
            1 => _ = bytes.split_off(..8)?,
            5 => _ = bytes.split_off(..4)?,
            // Groups are never written; the others do not exist.
            _ => return None,
        }
    }
    Some(())
}

fn varint(bytes: &mut &[u8]) -> Option<u64> {
    let mut value = 0;
    for shift in (0..70).step_by(7) {
        let byte = *bytes.split_off_first()?;
        // The tenth byte holds a single bit.
        if shift == 63 && byte > 1 {
            return None;
        }
        value |= u64::from(byte & 0x7f) << shift;
        if byte < 0x80 {
            return Some(value);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn is_fine(bytes: &[u8]) -> bool {
        is_traffic_pattern(&BASE64_STANDARD.encode(bytes))
    }

    #[test]
    fn only_patterns_mieru_reads_are_taken() {
        // seed 7, fragments with a pause of 100 ms, a nonce of 4 to 12 bytes that begins with 16 03.
        let good = [
            8, 7, 26, 4, 8, 1, 16, 100, 34, 12, 8, 1, 24, 4, 32, 12, 42, 4, b'1', b'6', b'0', b'3',
        ];
        assert!(is_fine(&good) && is_fine(&[]));
        for (broken, why) in [
            (vec![26, 4, 8, 1, 16, 101], "a longer pause than it allows"),
            (vec![34, 4, 24, 12, 32, 4], "a nonce of 12 to 4 bytes"),
            (vec![34, 4, 42, 2, b'1', b'g'], "a text that is no hex"),
            (vec![34, 3, 42, 1, b'1'], "half a byte"),
            (vec![42, 3, 8, 0x80, 2], "a padding of 256 bytes"),
            (vec![50, 2, 16, 17], "a rotation between the steps"),
            (vec![26, 9, 8, 1], "cut off"),
            (vec![0, 1], "a field without a number"),
        ] {
            assert!(!is_fine(&broken), "{why}");
        }
        assert!(is_fine(&[50, 2, 16, 32]));
        assert!(!is_traffic_pattern("no base64!"));
    }
}
