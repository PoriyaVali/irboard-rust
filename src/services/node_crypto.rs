//! Pure-Rust cryptographic and encoding helpers matching PHP Irboard's
//! `App\Utils\Helper` and `SodiumCompat` without adding any external crates.

use base64::prelude::{BASE64_STANDARD, BASE64_URL_SAFE_NO_PAD, Engine as _};
use sha2::{Digest, Sha256};

/// Compute lowercase hexadecimal RFC 1321 MD5 digest.
pub fn md5_hex(input: &[u8]) -> String {
    const K: [u32; 64] = [
        0xd76aa478, 0xe8c7b756, 0x242070db, 0xc1bdceee, 0xf57c0faf, 0x4787c62a, 0xa8304613, 0xfd469501, 0x698098d8,
        0x8b44f7af, 0xffff5bb1, 0x895cd7be, 0x6b901122, 0xfd987193, 0xa679438e, 0x49b40821, 0xf61e2562, 0xc040b340,
        0x265e5a51, 0xe9b6c7aa, 0xd62f105d, 0x02441453, 0xd8a1e681, 0xe7d3fbc8, 0x21e1cde6, 0xc33707d6, 0xf4d50d87,
        0x455a14ed, 0xa9e3e905, 0xfcefa3f8, 0x676f02d9, 0x8d2a4c8a, 0xfffa3942, 0x8771f681, 0x6d9d6122, 0xfde5380c,
        0xa4beea44, 0x4bdecfa9, 0xf6bb4b60, 0xbebfbc70, 0x289b7ec6, 0xeaa127fa, 0xd4ef3085, 0x04881d05, 0xd9d4d039,
        0xe6db99e5, 0x1fa27cf8, 0xc4ac5665, 0xf4292244, 0x432aff97, 0xab9423a7, 0xfc93a039, 0x655b59c3, 0x8f0ccc92,
        0xffeff47d, 0x85845dd1, 0x6fa87e4f, 0xfe2ce6e0, 0xa3014314, 0x4e0811a1, 0xf7537e82, 0xbd3af235, 0x2ad7d2bb,
        0xeb86d391,
    ];
    const S: [u32; 64] = [
        7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 5, 9, 14, 20, 5, 9, 14, 20, 5, 9, 14, 20, 5, 9, 14,
        20, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21, 6,
        10, 15, 21,
    ];

    let bit_len = (input.len() as u64).wrapping_mul(8);
    let mut msg = input.to_vec();
    msg.push(0x80);
    while (msg.len() % 64) != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_le_bytes());

    let mut a0: u32 = 0x6745_2301;
    let mut b0: u32 = 0xefcd_ab89;
    let mut c0: u32 = 0x98ba_dcfe;
    let mut d0: u32 = 0x1032_5476;

    for chunk in msg.as_chunks::<64>().0 {
        let mut m = [0u32; 16];
        for (idx, word) in m.iter_mut().enumerate() {
            let off = idx * 4;
            *word = u32::from_le_bytes([chunk[off], chunk[off + 1], chunk[off + 2], chunk[off + 3]]);
        }
        let (mut a, mut b, mut c, mut d) = (a0, b0, c0, d0);
        for i in 0..64 {
            let (f, g) = match i {
                0..=15 => ((b & c) | (!b & d), i),
                16..=31 => ((d & b) | (!d & c), (5 * i + 1) % 16),
                32..=47 => (b ^ c ^ d, (3 * i + 5) % 16),
                _ => (c ^ (b | !d), (7 * i) % 16),
            };
            let f = f.wrapping_add(a).wrapping_add(K[i]).wrapping_add(m[g]);
            a = d;
            d = c;
            c = b;
            b = b.wrapping_add(f.rotate_left(S[i]));
        }
        a0 = a0.wrapping_add(a);
        b0 = b0.wrapping_add(b);
        c0 = c0.wrapping_add(c);
        d0 = d0.wrapping_add(d);
    }

    let mut digest = [0u8; 16];
    digest[0..4].copy_from_slice(&a0.to_le_bytes());
    digest[4..8].copy_from_slice(&b0.to_le_bytes());
    digest[8..12].copy_from_slice(&c0.to_le_bytes());
    digest[12..16].copy_from_slice(&d0.to_le_bytes());
    hex_lower(&digest)
}

/// Exact equivalent of PHP `Helper::getServerKey($timestamp, $length)`.
pub fn server_key(created_at: i64, length: usize) -> String {
    let md5 = md5_hex(created_at.to_string().as_bytes());
    let n = length.min(md5.len());
    BASE64_STANDARD.encode(&md5.as_bytes()[..n])
}

/// Exact equivalent of PHP `Helper::uuidToBase64($uuid, $length)`.
pub fn uuid_to_base64(uuid: &str, length: usize) -> String {
    let n = length.min(uuid.len());
    BASE64_STANDARD.encode(&uuid.as_bytes()[..n])
}

/// Encode bytes as lowercase hex.
pub fn hex_lower(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        out.push(char::from_digit((b >> 4) as u32, 16).unwrap_or('0'));
        out.push(char::from_digit((b & 0x0f) as u32, 16).unwrap_or('0'));
    }
    out
}

/// Generate a cryptographically random byte vector using OS randomness (with UUIDv4 fallback).
pub fn random_bytes(len: usize) -> Vec<u8> {
    #[cfg(unix)]
    {
        if let Ok(mut f) = std::fs::File::open("/dev/urandom") {
            use std::io::Read;
            let mut buf = vec![0u8; len];
            if f.read_exact(&mut buf).is_ok() {
                return buf;
            }
        }
    }
    let mut out = Vec::with_capacity(len);
    while out.len() < len {
        let hash = Sha256::digest(uuid::Uuid::new_v4().as_bytes());
        let take = (len - out.len()).min(hash.len());
        out.extend_from_slice(&hash[..take]);
    }
    out
}

/// Generate a random lowercase hex key with `byte_len` bytes of entropy (`2 * byte_len` hex chars).
pub fn generate_hex_key(byte_len: usize) -> String {
    hex_lower(&random_bytes(byte_len))
}

/// Derive a deterministic 8-hex-char REALITY short ID from a private key.
pub fn generate_short_id(private_key: &str) -> String {
    let digest = Sha256::digest(private_key.as_bytes());
    hex_lower(&digest[..4])
}

// ============================================================================
// Pure RFC 7748 X25519 scalar multiplication over F_{2^255 - 19}
// ============================================================================

type Fe = [i64; 16];

fn fe_zero() -> Fe {
    [0; 16]
}

fn fe_one() -> Fe {
    let mut out = [0; 16];
    out[0] = 1;
    out
}

fn fe_carry(o: &mut Fe) {
    for i in 0..16 {
        o[i] += 1 << 16;
        let c = o[i] >> 16;
        if i < 15 {
            o[i + 1] += c - 1;
        } else {
            o[0] += 38 * (c - 1);
        }
        o[i] -= c << 16;
    }
}

fn fe_add(a: &Fe, b: &Fe) -> Fe {
    let mut o = [0i64; 16];
    for i in 0..16 {
        o[i] = a[i] + b[i];
    }
    o
}

fn fe_sub(a: &Fe, b: &Fe) -> Fe {
    let mut o = [0i64; 16];
    for i in 0..16 {
        o[i] = a[i] - b[i];
    }
    o
}

fn fe_mul(a: &Fe, b: &Fe) -> Fe {
    let mut t = [0i64; 31];
    for i in 0..16 {
        for j in 0..16 {
            t[i + j] += a[i] * b[j];
        }
    }
    for i in 0..15 {
        t[i] += 38 * t[i + 16];
    }
    let mut o = [0i64; 16];
    o.copy_from_slice(&t[..16]);
    fe_carry(&mut o);
    fe_carry(&mut o);
    o
}

fn fe_sq(a: &Fe) -> Fe {
    fe_mul(a, a)
}

fn fe_inv(a: &Fe) -> Fe {
    let mut c = *a;
    for i in (0..=253).rev() {
        c = fe_sq(&c);
        if i != 2 && i != 4 {
            c = fe_mul(&c, a);
        }
    }
    c
}

fn fe_cswap(p: &mut Fe, q: &mut Fe, b: i64) {
    let mask = !b.wrapping_sub(1);
    for i in 0..16 {
        let t = mask & (p[i] ^ q[i]);
        p[i] ^= t;
        q[i] ^= t;
    }
}

fn fe_from_bytes(input: &[u8; 32]) -> Fe {
    let mut o = [0i64; 16];
    for i in 0..16 {
        o[i] = i64::from(input[2 * i]) + (i64::from(input[2 * i + 1]) << 8);
    }
    o[15] &= 0x7fff;
    o
}

fn fe_to_bytes(n: &Fe) -> [u8; 32] {
    let mut t = *n;
    fe_carry(&mut t);
    fe_carry(&mut t);
    fe_carry(&mut t);
    for _ in 0..2 {
        let mut m = [0i64; 16];
        m[0] = t[0] - 0xffed;
        for i in 1..15 {
            m[i] = t[i] - 0xffff - ((m[i - 1] >> 16) & 1);
            m[i - 1] &= 0xffff;
        }
        m[15] = t[15] - 0x7fff - ((m[14] >> 16) & 1);
        let b = (m[15] >> 16) & 1;
        m[14] &= 0xffff;
        fe_cswap(&mut t, &mut m, 1 - b);
    }
    let mut out = [0u8; 32];
    for i in 0..16 {
        out[2 * i] = (t[i] & 0xff) as u8;
        out[2 * i + 1] = ((t[i] >> 8) & 0xff) as u8;
    }
    out
}

/// Pure RFC 7748 X25519 scalar multiplication.
pub fn x25519(scalar: &[u8; 32], u_coord: &[u8; 32]) -> [u8; 32] {
    let mut z = *scalar;
    z[0] &= 248;
    z[31] &= 127;
    z[31] |= 64;

    let x = fe_from_bytes(u_coord);
    let mut a = fe_one();
    let mut b = x;
    let mut c = fe_zero();
    let mut d = fe_one();
    let c121665 = {
        let mut f = fe_zero();
        f[0] = 0xdb41;
        f[1] = 1;
        f
    };

    for i in (0..=254).rev() {
        let r = i64::from((z[i >> 3] >> (i & 7)) & 1);
        fe_cswap(&mut a, &mut b, r);
        fe_cswap(&mut c, &mut d, r);

        let e = fe_add(&a, &c);
        let aa = fe_sub(&a, &c);
        let bb = fe_add(&b, &d);
        let cc = fe_sub(&b, &d);
        let da = fe_mul(&cc, &e);
        let cb = fe_mul(&bb, &aa);
        let e2 = fe_sq(&e);
        let aa2 = fe_sq(&aa);

        let t1 = fe_add(&da, &cb);
        let t2 = fe_sub(&da, &cb);
        b = fe_sq(&t1);
        d = fe_mul(&x, &fe_sq(&t2));
        a = fe_mul(&e2, &aa2);
        let diff = fe_sub(&e2, &aa2);
        c = fe_mul(&diff, &fe_add(&e2, &fe_mul(&c121665, &diff)));

        fe_cswap(&mut a, &mut b, r);
        fe_cswap(&mut c, &mut d, r);
    }

    let inv_c = fe_inv(&c);
    fe_to_bytes(&fe_mul(&a, &inv_c))
}

/// Generate an X25519 keypair encoded as URL-safe unpadded base64 `(private_key, public_key)`.
pub fn generate_x25519_keypair() -> (String, String) {
    let raw = random_bytes(32);
    let mut sk = [0u8; 32];
    sk.copy_from_slice(&raw);
    sk[0] &= 248;
    sk[31] &= 127;
    sk[31] |= 64;
    let mut base = [0u8; 32];
    base[0] = 9;
    let pk = x25519(&sk, &base);
    (BASE64_URL_SAFE_NO_PAD.encode(sk), BASE64_URL_SAFE_NO_PAD.encode(pk))
}

// ============================================================================
// TrustTunnel RFC 9000 QUIC-varint TLV binary URI encoder
// Matches PHP `App\Utils\Helper::buildTrusttunnelUri()`
// ============================================================================

fn tt_varint(n: usize) -> Vec<u8> {
    if n <= 0x3f {
        vec![n as u8]
    } else if n <= 0x3fff {
        ((n as u16) | 0x4000).to_be_bytes().to_vec()
    } else {
        ((n as u32) | 0x8000_0000).to_be_bytes().to_vec()
    }
}

fn tt_tlv(tag: u8, value: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(1 + 4 + value.len());
    out.extend_from_slice(&tt_varint(usize::from(tag)));
    out.extend_from_slice(&tt_varint(value.len()));
    out.extend_from_slice(value);
    out
}

pub struct TrustTunnelUriParams<'a> {
    pub hostname: &'a str,
    pub host: &'a str,
    pub port: i64,
    pub uuid: &'a str,
    pub name: &'a str,
    pub cert_type: &'a str,
    pub custom_sni: &'a str,
    pub anti_dpi: bool,
    pub client_random_prefix: &'a str,
    pub upstream_protocol: &'a str,
    pub has_ipv6: bool,
    pub dns_upstreams: &'a str,
}

/// Build an exact TrustTunnel binary TLV deeplink URI (`tt://?<base64url>`).
pub fn build_trusttunnel_uri(p: &TrustTunnelUriParams<'_>) -> String {
    let mut payload = Vec::new();
    let hostname = if p.hostname.trim().is_empty() {
        p.host
    } else {
        p.hostname.trim()
    };
    payload.extend_from_slice(&tt_tlv(0x01, hostname.as_bytes()));
    payload.extend_from_slice(&tt_tlv(0x02, format!("{}:{}", p.host, p.port).as_bytes()));
    payload.extend_from_slice(&tt_tlv(0x05, p.uuid.as_bytes()));
    payload.extend_from_slice(&tt_tlv(0x06, p.uuid.as_bytes()));
    payload.extend_from_slice(&tt_tlv(0x0c, p.name.as_bytes()));

    let ct = if p.cert_type.trim().is_empty() {
        "self-signed"
    } else {
        p.cert_type.trim()
    };
    if ct == "self-signed" {
        payload.extend_from_slice(&tt_tlv(0x07, &[0x01]));
    }
    if !p.custom_sni.trim().is_empty() {
        payload.extend_from_slice(&tt_tlv(0x03, p.custom_sni.trim().as_bytes()));
    }
    if p.anti_dpi {
        payload.extend_from_slice(&tt_tlv(0x0a, &[0x01]));
    }
    if !p.client_random_prefix.trim().is_empty() {
        payload.extend_from_slice(&tt_tlv(0x0b, p.client_random_prefix.trim().as_bytes()));
    }
    if !p.upstream_protocol.trim().is_empty() {
        let code = if p.upstream_protocol.trim().eq_ignore_ascii_case("http3") {
            0x02
        } else {
            0x01
        };
        payload.extend_from_slice(&tt_tlv(0x09, &[code]));
    }
    if p.has_ipv6 {
        payload.extend_from_slice(&tt_tlv(0x04, &[0x01]));
    }
    if !p.dns_upstreams.trim().is_empty() {
        let mut joined = Vec::new();
        for item in p.dns_upstreams.split([',', '\n', '\r']) {
            let trimmed = item.trim();
            if trimmed.is_empty() {
                continue;
            }
            joined.extend_from_slice(&tt_varint(trimmed.len()));
            joined.extend_from_slice(trimmed.as_bytes());
        }
        if !joined.is_empty() {
            payload.extend_from_slice(&tt_tlv(0x0d, &joined));
        }
    }

    format!("tt://?{}", BASE64_URL_SAFE_NO_PAD.encode(&payload))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn md5_and_server_key_match_rfc_and_php() {
        assert_eq!(md5_hex(b""), "d41d8cd98f00b204e9800998ecf8427e");
        assert_eq!(md5_hex(b"abc"), "900150983cd24fb0d6963f7d28e17f72");
        let ts = 1_700_000_000_i64;
        let expected_16 = BASE64_STANDARD.encode(&md5_hex(b"1700000000").as_bytes()[..16]);
        assert_eq!(server_key(ts, 16), expected_16);
    }

    #[test]
    fn x25519_matches_rfc7748_alice_vector() {
        fn parse_hex(s: &str) -> [u8; 32] {
            let mut out = [0u8; 32];
            for i in 0..32 {
                out[i] = u8::from_str_radix(&s[2 * i..2 * i + 2], 16).unwrap();
            }
            out
        }
        // RFC 7748 section 6.1
        let alice_priv = parse_hex("77076d0a7318a57d3c16c17251b26645df4c2f87ebc0992ab177fba51db92c2a");
        let expected_alice_pub = parse_hex("8520f0098930a754748b7ddcb43ef75a0dbf3a0d26381af4eba4a98eaa9b4e6a");
        let mut base = [0u8; 32];
        base[0] = 9;
        assert_eq!(x25519(&alice_priv, &base), expected_alice_pub);

        let (sk, pk) = generate_x25519_keypair();
        assert_eq!(BASE64_URL_SAFE_NO_PAD.decode(&sk).unwrap().len(), 32);
        assert_eq!(BASE64_URL_SAFE_NO_PAD.decode(&pk).unwrap().len(), 32);
    }

    #[test]
    fn trusttunnel_uri_encodes_valid_tlv_records() {
        let uri = build_trusttunnel_uri(&TrustTunnelUriParams {
            hostname: "tt.example.com",
            host: "1.2.3.4",
            port: 443,
            uuid: "00000000-0000-0000-0000-000000000001",
            name: "TT-Node",
            cert_type: "self-signed",
            custom_sni: "sni.example.com",
            anti_dpi: true,
            client_random_prefix: "ab",
            upstream_protocol: "http3",
            has_ipv6: true,
            dns_upstreams: "https://1.1.1.1/dns-query,tls://8.8.8.8",
        });
        assert!(uri.starts_with("tt://?"));
        let bytes = BASE64_URL_SAFE_NO_PAD.decode(&uri[6..]).unwrap();
        let mut pos = 0usize;
        let mut tags = Vec::new();
        while pos < bytes.len() {
            let tag = bytes[pos];
            pos += 1;
            let len = bytes[pos] as usize;
            pos += 1;
            tags.push((tag, bytes[pos..pos + len].to_vec()));
            pos += len;
        }
        assert!(tags.iter().any(|(t, v)| *t == 0x01 && v == b"tt.example.com"));
        assert!(tags.iter().any(|(t, v)| *t == 0x02 && v == b"1.2.3.4:443"));
        assert!(tags.iter().any(|(t, v)| *t == 0x07 && v == &[0x01]));
        assert!(tags.iter().any(|(t, v)| *t == 0x09 && v == &[0x02]));
        assert!(tags.iter().any(|(t, v)| *t == 0x0a && v == &[0x01]));
        assert!(tags.iter().any(|(t, v)| *t == 0x0d && !v.is_empty()));
    }
}
