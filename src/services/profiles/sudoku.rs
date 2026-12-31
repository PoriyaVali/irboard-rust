//! Each customer's key of a Sudoku node V2bX serves.
//!
//! A Sudoku server works from the public key of a master private key x, and a client from the public key its split key
//! r || k adds up to. So every customer can hold a split of their own, r || x-r, and the split tells the node who is
//! connecting. V2bX makes the same r from x and the customer's UUID (core/mihomo/sudoku.go), as does PHP Irboard
//! (app/Protocols/Mihomo/SudokuKeys.php); a change here is a change there. The master key itself lets its holder
//! connect as anybody, so it goes to the node and to nobody else.

use crate::services::node_crypto;
use sha2::{Digest as _, Sha512};

const DOMAIN: &[u8] = b"irboard/sudoku/user-key/v1";

/// The order of the ed25519 group, 2^252 + 27742317777372353535851937790883648493, lowest word first.
const ORDER: Scalar = [0x5812_631a_5cf5_d3ed, 0x14de_f9de_a2f7_9cd6, 0, 0x1000_0000_0000_0000];

type Scalar = [u64; 4];

/// a - b, and whether b was the larger.
fn minus(a: Scalar, b: Scalar) -> (Scalar, bool) {
    let mut out = [0; 4];
    let mut borrow = false;
    for i in 0..4 {
        let (step, under) = a[i].overflowing_sub(b[i]);
        let (step, again) = step.overflowing_sub(u64::from(borrow));
        out[i] = step;
        borrow = under || again;
    }
    (out, borrow)
}

fn plus(a: Scalar, b: Scalar) -> Scalar {
    let mut out = [0; 4];
    let mut carry = false;
    for i in 0..4 {
        let (step, over) = a[i].overflowing_add(b[i]);
        let (step, again) = step.overflowing_add(u64::from(carry));
        out[i] = step;
        carry = over || again;
    }
    out
}

/// A little-endian number of any length modulo the group order.
fn reduce(number: &[u8]) -> Scalar {
    let mut rest: Scalar = [0; 4];
    for byte in number.iter().rev() {
        for bit in (0..8).rev() {
            // The rest is below 2^253, so doubling it never overflows.
            rest = plus(rest, rest);
            rest[0] |= u64::from(byte >> bit & 1);
            let (less, below) = minus(rest, ORDER);
            if !below {
                rest = less;
            }
        }
    }
    rest
}

fn bytes(scalar: Scalar) -> [u8; 32] {
    let mut out = [0; 32];
    for (chunk, word) in out.as_chunks_mut().0.iter_mut().zip(scalar) {
        *chunk = word.to_le_bytes();
    }
    out
}

/// The 32 bytes 64 hex digits stand for.
fn decode(key: &str) -> Option<[u8; 32]> {
    if key.len() != 64 {
        return None;
    }
    let mut out = [0; 32];
    for (byte, [high, low]) in out.iter_mut().zip(key.as_bytes().as_chunks().0) {
        *byte = ((*high as char).to_digit(16)? * 16 + (*low as char).to_digit(16)?) as u8;
    }
    Some(out)
}

/// A new master private key, 64 hex digits.
pub fn generate() -> String {
    loop {
        let key = reduce(&node_crypto::random_bytes(64));
        if key != [0; 4] {
            return node_crypto::hex_lower(&bytes(key));
        }
    }
}

/// Why a text cannot be the master private key of a node V2bX serves.
pub fn problem(key: &str) -> Option<&'static str> {
    let Some(x) = decode(key) else {
        return Some("در حالت V2bX، کلید Sudoku کلید خصوصی اصلی با ۶۴ رقم hex است؛ برای ساخت خودکار خالی بگذارید.");
    };
    let reduced = reduce(&x);
    if reduced == [0; 4] || bytes(reduced) != x {
        return Some("این مقدار کلید خصوصی ed25519 معتبری نیست؛ برای ساخت خودکار خالی بگذارید.");
    }
    None
}

/// The customer's split of a master key, or None when the master is not one V2bX serves with.
pub fn user_key(master: &str, uuid: &str) -> Option<String> {
    if problem(master).is_some() {
        return None;
    }
    let x = decode(master)?;
    let mut hash = Sha512::new();
    for part in [DOMAIN, &[0], &x, uuid.as_bytes()] {
        hash.update(part);
    }
    let r = reduce(&hash.finalize());
    let (rest, below) = minus(reduce(&x), r);
    let rest = if below { plus(rest, ORDER) } else { rest };
    Some(node_crypto::hex_lower(&bytes(r)) + &node_crypto::hex_lower(&bytes(rest)))
}

#[cfg(test)]
mod tests {
    use super::*;

    const MASTER: &str = "1a1786c2533e7d5b5b1015d717ea8ce09165858dec91327c66bb958dcbd0050a";

    #[test]
    fn keys_equal_php_irboards() {
        // Made by SudokuKeys::userKey() of PHP Irboard; the first is the one its test and V2bX share.
        let vectors = include_str!("../../../tests/fixtures/profiles/sudoku.json");
        let vectors: Vec<serde_json::Value> = serde_json::from_str(vectors).unwrap();
        assert_eq!(vectors.len(), 17);
        for v in vectors {
            let [master, uuid, key] = ["master", "uuid", "key"].map(|name| v[name].as_str().unwrap());
            assert_eq!(user_key(master, uuid).as_deref(), Some(key), "{master} {uuid}");
        }
    }

    #[test]
    fn a_split_adds_up_to_the_master_and_is_the_customers_own() {
        let (one, two) = (user_key(MASTER, "a").unwrap(), user_key(MASTER, "b").unwrap());
        assert_ne!(one, two);
        for key in [one, two] {
            let half = |part: &str| reduce(&decode(part).unwrap());
            let sum = plus(half(&key[..64]), half(&key[64..]));
            let sum = match minus(sum, ORDER) {
                (less, false) => less,
                _ => sum,
            };
            assert_eq!(node_crypto::hex_lower(&bytes(sum)), MASTER);
        }
    }

    #[test]
    fn only_reduced_scalars_are_masters() {
        for _ in 0..50 {
            assert_eq!(problem(&generate()), None);
        }
        assert_eq!(problem(&MASTER.to_uppercase()), None);
        let order = "edd3f55c1a631258d69cf7a2def9de1400000000000000000000000000000010";
        for bad in [
            "",
            "11111111-2222-3333-4444-555555555555",
            &MASTER[1..],
            &"0".repeat(64),
            &"f".repeat(64),
            order,
        ] {
            assert!(problem(bad).is_some(), "{bad}");
            assert_eq!(user_key(bad, "a"), None);
        }
        // The order less one is the largest.
        assert_eq!(problem(&order.replacen("ed", "ec", 1)), None);
        assert_eq!(reduce(&[0xff; 64]), reduce(&bytes(reduce(&[0xff; 64]))));
    }
}
