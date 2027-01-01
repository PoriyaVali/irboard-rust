//! WebP: how large a picture is. Reading one comes later.

use super::Picture;

pub fn measure(bytes: &[u8]) -> Option<(usize, usize)> {
    let body = bytes.get(20..)?;
    let small = |at: usize| {
        Some(usize::from(
            u16::from_le_bytes(*body.get(at..)?.first_chunk()?) & 0x3FFF,
        ))
    };
    let long = |at: usize| {
        let [a, b, c] = *body.get(at..)?.first_chunk()?;
        Some(usize::from(a) + (usize::from(b) << 8) + (usize::from(c) << 16) + 1)
    };
    match &bytes[12..16] {
        b"VP8 " => Some((small(6)?, small(8)?)),
        b"VP8L" => {
            let bits = u32::from_le_bytes(*body.get(1..)?.first_chunk()?) as usize;
            Some(((bits & 0x3FFF) + 1, (bits >> 14 & 0x3FFF) + 1))
        }
        b"VP8X" => Some((long(4)?, long(7)?)),
        _ => None,
    }
}

pub fn read(_bytes: &[u8]) -> Option<Picture> {
    None
}
