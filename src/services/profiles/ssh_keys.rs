//! Host keys of SSH nodes, read as golang.org/x/crypto/ssh reads them in mihomo (PHP Irboard: Mihomo/SshKeys.php).
//! Mihomo refuses a whole profile for one host key it cannot parse.

use base64::{
    Engine as _,
    alphabet::STANDARD,
    engine::{GeneralPurpose, GeneralPurposeConfig},
};

/// Go's `base64.StdEncoding`: padded, and careless about the last character's unused bits.
const BASE64: GeneralPurpose = GeneralPurpose::new(
    &STANDARD,
    GeneralPurposeConfig::new().with_decode_allow_trailing_bits(true),
);

/// The algorithms that make a server show one of the pinned keys. Left to itself the client prefers ECDSA, so a server
/// that has such a key as well shows that one, and a pinned Ed25519 or RSA key never matches.
pub fn host_key_algorithms<'a>(entries: impl IntoIterator<Item = &'a str>) -> Vec<&'static str> {
    let mut algorithms = Vec::new();
    for entry in entries {
        let offered: &[&'static str] = match host_key_type(entry) {
            Some("ssh-rsa") => &["rsa-sha2-512", "rsa-sha2-256", "ssh-rsa"],
            Some("ssh-ed25519") => &["ssh-ed25519"],
            Some("ecdsa-sha2-nistp256") => &["ecdsa-sha2-nistp256"],
            Some("ecdsa-sha2-nistp384") => &["ecdsa-sha2-nistp384"],
            Some(_) => &["ecdsa-sha2-nistp521"],
            None => &[],
        };
        for algorithm in offered {
            if !algorithms.contains(algorithm) {
                algorithms.push(*algorithm);
            }
        }
    }
    algorithms
}

/// The type of the key a line like `ssh-ed25519 AAAA…` holds, or None unless a server can present it. Options or the
/// host names of a known_hosts line may come first.
pub fn host_key_type(entry: &str) -> Option<&'static str> {
    entry.split('\n').find_map(|line| {
        let line = line.split('\r').next().unwrap_or_default().trim();
        if line.is_empty() || line.starts_with('#') {
            return None;
        }
        let (first, rest) = line.split_once([' ', '\t'])?;
        if let Some(kind) = authorized_key(first, rest) {
            return Some(kind);
        }
        let mut quoted = false;
        let mut previous = ' ';
        let options = line.find(|c| {
            if c == '"' && previous != '\\' {
                quoted = !quoted;
            }
            previous = c;
            !quoted && matches!(c, ' ' | '\t')
        })?;
        let (kind, rest) = line[options..]
            .trim_start_matches([' ', '\t'])
            .split_once([' ', '\t'])?;
        authorized_key(kind, rest)
    })
}

/// Newer releases of x/crypto also want the name in front to be the key's own type.
fn authorized_key(kind: &str, rest: &str) -> Option<&'static str> {
    let encoded = rest.trim().split([' ', '\t']).next()?;
    let blob = BASE64.decode(encoded).ok()?;
    public_key(&blob).filter(|found| *found == kind)
}

fn public_key(blob: &[u8]) -> Option<&'static str> {
    let mut parts = Parts(blob);
    let kind = match parts.next()? {
        b"ssh-ed25519" => {
            (parts.next()?.len() == 32).then_some(())?;
            "ssh-ed25519"
        }
        b"ssh-rsa" => {
            let [exponent, modulus] = [positive(parts.next()?)?, positive(parts.next()?)?];
            let small = exponent.iter().fold(0_u32, |n, byte| n << 8 | u32::from(*byte));
            (exponent.len() <= 3 && small >= 3 && small % 2 == 1 && modulus.len() <= 2048).then_some(())?;
            "ssh-rsa"
        }
        // DSA is obsolete; certificates and security keys are never a server's plain host key.
        named => {
            let curve = CURVES.iter().find(|curve| curve.key_type.as_bytes() == named)?;
            (parts.next()? == curve.name && curve.has(parts.next()?)).then_some(())?;
            curve.key_type
        }
    };
    parts.0.is_empty().then_some(kind)
}

/// The length-prefixed strings of SSH's wire format.
struct Parts<'a>(&'a [u8]);

impl<'a> Parts<'a> {
    fn next(&mut self) -> Option<&'a [u8]> {
        let (length, rest) = self.0.split_first_chunk::<4>()?;
        let (part, rest) = rest.split_at_checked(u32::from_be_bytes(*length) as usize)?;
        self.0 = rest;
        Some(part)
    }
}

/// The digits of a positive number, without leading zeros.
fn positive(number: &[u8]) -> Option<&[u8]> {
    let start = number.iter().position(|byte| *byte != 0)?;
    (number[0] < 0x80).then_some(&number[start..])
}

/// y² = x³ - 3x + b over a prime field.
struct Curve {
    name: &'static [u8],
    key_type: &'static str,
    size: usize,
    prime: &'static str,
    b: &'static str,
}

const CURVES: [Curve; 3] = [
    Curve {
        name: b"nistp256",
        key_type: "ecdsa-sha2-nistp256",
        size: 32,
        prime: "ffffffff00000001000000000000000000000000ffffffffffffffffffffffff",
        b: "5ac635d8aa3a93e7b3ebbd55769886bc651d06b0cc53b0f63bce3c3e27d2604b",
    },
    Curve {
        name: b"nistp384",
        key_type: "ecdsa-sha2-nistp384",
        size: 48,
        prime: "fffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffeffffffff0000000000000000ffffffff",
        b: "b3312fa7e23ee7e4988e056be3f82d19181d9c6efe8141120314088f5013875ac656398d8a2ed19d2a85c8edd3ec2aef",
    },
    Curve {
        name: b"nistp521",
        key_type: "ecdsa-sha2-nistp521",
        size: 66,
        prime: "01ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff",
        b: "0051953eb9618e1c9a1f929a21a0b68540eea2da725b99b315f3b8b489918ef109e156193951ec7e937b1652c0bd3bb1bf073573df883d2c34f1ef451fd46b503f00",
    },
];

/// Whether these bytes are an uncompressed point on one of the curves.
pub(super) fn is_point(point: &[u8]) -> bool {
    CURVES.iter().any(|curve| curve.has(point))
}

/// Up to 576 bits, lowest word first.
type Number = [u64; 9];

impl Curve {
    /// Whether these bytes are an uncompressed point on the curve.
    fn has(&self, point: &[u8]) -> bool {
        if point.len() != 1 + 2 * self.size || point[0] != 4 {
            return false;
        }
        let p = from_hex(self.prime);
        let [x, y] = [1, 1 + self.size].map(|at| from_digits(point[at..at + self.size].iter().map(|b| (*b, 8))));
        if !below(&x, &p) || !below(&y, &p) {
            return false;
        }
        let cube = multiply(&multiply(&x, &x, &p), &x, &p);
        let thrice = add(&add(&x, &x, &p), &x, &p);
        let right = subtract(&add(&cube, &from_hex(self.b), &p), &thrice, &p);
        multiply(&y, &y, &p) == right
    }
}

fn from_hex(digits: &str) -> Number {
    from_digits(digits.bytes().map(|d| ((d as char).to_digit(16).unwrap_or(0) as u8, 4)))
}

/// Digits of a few bits each, the highest first.
fn from_digits(digits: impl Iterator<Item = (u8, u32)>) -> Number {
    digits.fold([0; 9], |mut number, (digit, bits)| {
        let mut carry = u64::from(digit);
        for word in &mut number {
            let high = *word >> (64 - bits);
            *word = *word << bits | carry;
            carry = high;
        }
        number
    })
}

fn below(a: &Number, b: &Number) -> bool {
    a.iter().rev().cmp(b.iter().rev()).is_lt()
}

/// a - b for a no smaller than b.
fn less(a: &Number, b: &Number) -> Number {
    let mut out = [0; 9];
    let mut borrow = false;
    for i in 0..9 {
        let (step, under) = a[i].overflowing_sub(b[i]);
        let (step, again) = step.overflowing_sub(u64::from(borrow));
        out[i] = step;
        borrow = under || again;
    }
    out
}

fn add(a: &Number, b: &Number, p: &Number) -> Number {
    let mut out = [0; 9];
    let mut carry = false;
    for i in 0..9 {
        let (step, over) = a[i].overflowing_add(b[i]);
        let (step, again) = step.overflowing_add(u64::from(carry));
        out[i] = step;
        carry = over || again;
    }
    if below(&out, p) { out } else { less(&out, p) }
}

fn subtract(a: &Number, b: &Number, p: &Number) -> Number {
    if below(a, b) {
        less(&add_raw(a, p), b)
    } else {
        less(a, b)
    }
}

/// a + p without reducing; 576 bits hold it.
fn add_raw(a: &Number, p: &Number) -> Number {
    let mut out = [0; 9];
    let mut carry = 0_u128;
    for i in 0..9 {
        let sum = u128::from(a[i]) + u128::from(p[i]) + carry;
        out[i] = sum as u64;
        carry = sum >> 64;
    }
    out
}

fn multiply(a: &Number, b: &Number, p: &Number) -> Number {
    let mut out = [0; 9];
    let top = p.iter().rposition(|word| *word != 0).unwrap_or(0);
    for word in a[..=top].iter().rev() {
        for bit in (0..64).rev() {
            out = add(&out, &out, p);
            if word >> bit & 1 == 1 {
                out = add(&out, b, p);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    // Keys made for this test only.
    const ED25519: &str = "AAAAC3NzaC1lZDI1NTE5AAAAINHP1hUccEq1pFYQiIkCPZNGhm5U9Z3VmiiFhHj9eWe+";
    const RSA: &str = "AAAAB3NzaC1yc2EAAAADAQABAAABAQDTLqBZ3olGQDHxSiEvjoy/p+cUQ20bhOYMssqN/5WK7mUNTh9m6YKON8otHSILDESk9EO3GkClmprpiwxTVi+pFSc5MLUyWEuZ4bFQwKQoVx71F1azSPQzg92BkU17Rrc/jhd9PQuR0LnIpH5UbJ/g5JJvu2DmXAPZyoA3tgyJ0gcYdfDeC41FJkgL+pymYQfCrV3BWtnD6BU1MHhZZGmsMpNIqzhjDRP1Ru4pEL/svQOp7YNdWu+HaVL1ZXaTM0/Bik0pl9MMvhCRNFHXGEQ8oZ/WHlA+GA7WtrPINCEU5PI2Xde5snSqHiWisEAEBv7ukxkL4M+xAh4amVTGZIhz";
    const P256: &str = "AAAAE2VjZHNhLXNoYTItbmlzdHAyNTYAAAAIbmlzdHAyNTYAAABBBNMOQiCMeLTGlZ1Q/SiHPTRKD0l46MulPvsIlfFvtVdHAUaP71S4Cku1pfDNbIC0iWIFPH8eXFgzbwsq3xGTxb0=";
    const P384: &str = "AAAAE2VjZHNhLXNoYTItbmlzdHAzODQAAAAIbmlzdHAzODQAAABhBApy83BXLWPUhEmG/UjLVfxjWwMpyFSpXsqc5BKBp0DUbuIoCGAggT9vXM6r849nfXDhQcAYCIZ7R6AK9wH956n2Ib5ViOnLb7UwBCpvJl3h1cGNYxbxDyQW8bcdsmnWDQ==";
    const P521: &str = "AAAAE2VjZHNhLXNoYTItbmlzdHA1MjEAAAAIbmlzdHA1MjEAAACFBAG+6fYOV1aYS3p6fn35+YX+PkcyYX1W7hhEbsivwmBb8LWgLv9WQXRbffmK0iHDPqfww1EeSgxN6W2zn0U4hxMfgAAHKxXDhom2OKRpAbzTQSNc5jguaubD5PrrzCpk0hNslbcXqfm3J0FFG65OdPdwXDmpqpnNhO/+1bHZIBhxoGa23g==";

    #[test]
    fn every_kind_of_host_key_is_known() {
        for (kind, key) in [
            ("ssh-ed25519", ED25519),
            ("ssh-rsa", RSA),
            ("ecdsa-sha2-nistp256", P256),
            ("ecdsa-sha2-nistp384", P384),
            ("ecdsa-sha2-nistp521", P521),
        ] {
            for line in [
                format!("{kind} {key}"),
                format!("  {kind}\t{key} root@node  \r\nssh-dss nothing"),
                format!("# made by ssh-keyscan\n\nnode.example.org,192.0.2.1 {kind} {key}"),
                format!("command=\"echo \\\"a b\\\"\",no-pty {kind} {key} me"),
            ] {
                assert_eq!(host_key_type(&line), Some(kind), "{line}");
            }
            // Another type in front, a changed or a cut key.
            let other = if kind == "ssh-rsa" { "ssh-ed25519" } else { "ssh-rsa" };
            let mut changed = BASE64.decode(key).unwrap();
            changed.push(0);
            assert_eq!(host_key_type(&format!("{other} {key}")), None);
            assert_eq!(host_key_type(&format!("{kind} {}", BASE64.encode(&changed))), None);
            assert_eq!(host_key_type(&format!("{kind} {}", &key[4..])), None);
            assert_eq!(host_key_type(&format!("{kind} {}", &key[..key.len() - 4])), None);
            assert_eq!(host_key_type(key), None);
        }
    }

    #[test]
    fn a_point_beside_the_curve_is_no_key() {
        for (kind, key) in [
            ("ecdsa-sha2-nistp256", P256),
            ("ecdsa-sha2-nistp384", P384),
            ("ecdsa-sha2-nistp521", P521),
        ] {
            let mut blob = BASE64.decode(key).unwrap();
            *blob.last_mut().unwrap() ^= 1;
            assert_eq!(host_key_type(&format!("{kind} {}", BASE64.encode(&blob))), None);
        }
    }

    #[test]
    fn the_client_asks_for_the_pinned_keys() {
        let line = |kind: &str, key: &str| format!("{kind} {key}");
        let [ed, rsa, ec] = [
            line("ssh-ed25519", ED25519),
            line("ssh-rsa", RSA),
            line("ecdsa-sha2-nistp384", P384),
        ];
        assert_eq!(
            host_key_algorithms([&*ed, &*rsa, &*ed, &*ec, "none"]),
            [
                "ssh-ed25519",
                "rsa-sha2-512",
                "rsa-sha2-256",
                "ssh-rsa",
                "ecdsa-sha2-nistp384"
            ]
        );
        assert!(host_key_algorithms([]).is_empty());
    }
}
