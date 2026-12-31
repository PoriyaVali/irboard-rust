//! Pictures of card transfers. One sent from the app or the site is kept on the panel's own disk;
//! one sent to the bot stays at Telegram, and is fetched when it could not be copied.
//!
//! The app sends a picture as base64 inside JSON: every relay in front of the panel carries JSON.

use crate::models::CardPayment;
use crate::services::platform;
use base64::prelude::{BASE64_STANDARD, Engine as _};
use laravel::storage;
use uuid::Uuid;

/// The app sends a JPEG of a few hundred KB.
const MAX_BYTES: usize = 3 * 1024 * 1024;
const MAX_PIXELS: u32 = 10_000;
/// The folder PHP Irboard keeps them in, so that an imported panel's pictures can simply be copied.
const DIR: &str = "card-receipts";

/// A picture that was read and accepted, not stored yet.
#[derive(Debug)]
pub struct Receipt {
    bytes: Vec<u8>,
    extension: &'static str,
}

/// Read a picture as the app sends it: base64, with or without a `data:` prefix.
pub fn decode(data: &str) -> laravel::Result<Receipt> {
    let refuse = |why: &'static str| Err(laravel::abort_with(400, why));
    let data = match data.split_once(";base64,") {
        Some((kind, rest))
            if kind
                .get(..11)
                .is_some_and(|start| start.eq_ignore_ascii_case("data:image/")) =>
        {
            rest
        }
        _ => data,
    };
    let data: String = data.split_ascii_whitespace().collect();
    if data.is_empty() {
        return refuse("تصویر رسید خالی است");
    }
    if data.len() > MAX_BYTES.div_ceil(3) * 4 {
        return refuse("حجم تصویر رسید بیش از حد مجاز است");
    }
    match BASE64_STANDARD.decode(data) {
        Ok(bytes) if !bytes.is_empty() => accept(bytes),
        _ => refuse("تصویر رسید خوانا نیست"),
    }
}

/// Take a picture's bytes if they are a JPG, PNG, or WebP of a sensible size.
pub fn accept(bytes: Vec<u8>) -> laravel::Result<Receipt> {
    if bytes.len() > MAX_BYTES {
        return Err(laravel::abort_with(400, "حجم تصویر رسید بیش از حد مجاز است"));
    }
    let Some((extension, width, height)) = picture(&bytes) else {
        return Err(laravel::abort_with(400, "فقط تصویر JPG، PNG یا WebP پذیرفته می‌شود"));
    };
    if !(1..=MAX_PIXELS).contains(&width) || !(1..=MAX_PIXELS).contains(&height) {
        return Err(laravel::abort_with(400, "ابعاد تصویر رسید نامعتبر است"));
    }
    Ok(Receipt { bytes, extension })
}

/// Store a picture and return its path.
pub async fn save(card_payment_id: u64, receipt: Receipt) -> laravel::Result<String> {
    let random = Uuid::new_v4().simple().to_string();
    let path = format!("{DIR}/{card_payment_id}-{}.{}", &random[..16], receipt.extension);
    storage::put(&path, receipt.bytes).await?;
    Ok(path)
}

/// Remove a picture that was replaced, or whose claim was not accepted.
pub async fn delete(path: Option<&str>) {
    if let Some(path) = path.filter(|path| !path.is_empty()) {
        let _ = storage::delete(path).await;
    }
}

/// The picture of a payment and its media type, or `None` when it has none or it is gone.
pub async fn read(card: &CardPayment) -> laravel::Result<Option<(Vec<u8>, &'static str)>> {
    let bytes = if let Some(path) = card.receipt_path.as_deref().filter(|path| !path.is_empty()) {
        storage::get(path).await.ok().map(|bytes| bytes.as_ref().to_vec())
    } else if let Some(id) = card.receipt_file_id.as_deref().filter(|id| !id.is_empty()) {
        platform::fetch_telegram_file_bytes(id).await?
    } else {
        None
    };
    Ok(bytes.map(|bytes| {
        let mime = if bytes.starts_with(PNG) {
            "image/png"
        } else if is_webp(&bytes) {
            "image/webp"
        } else {
            "image/jpeg"
        };
        (bytes, mime)
    }))
}

pub fn attached(card: &CardPayment) -> bool {
    [&card.receipt_path, &card.receipt_file_id]
        .iter()
        .any(|receipt| receipt.as_deref().is_some_and(|receipt| !receipt.is_empty()))
}

const PNG: &[u8] = b"\x89PNG\r\n\x1a\n";

fn is_webp(data: &[u8]) -> bool {
    data.starts_with(b"RIFF") && data.get(8..12) == Some(b"WEBP")
}

/// The kind and the width and height of a picture, from its first bytes.
fn picture(data: &[u8]) -> Option<(&'static str, u32, u32)> {
    let be16 = |at: usize| Some(u32::from(u16::from_be_bytes(data.get(at..at + 2)?.try_into().ok()?)));
    let be32 = |at: usize| Some(u32::from_be_bytes(data.get(at..at + 4)?.try_into().ok()?));
    let le24 = |at: usize| {
        let bytes = data.get(at..at + 3)?;
        Some(u32::from(bytes[0]) | u32::from(bytes[1]) << 8 | u32::from(bytes[2]) << 16)
    };

    if data.starts_with(PNG) {
        return Some(("png", be32(16)?, be32(20)?));
    }
    if data.starts_with(&[0xFF, 0xD8, 0xFF]) {
        let mut at = 2;
        loop {
            // A marker is 0xFF and its kind; more 0xFF may come before it, and some cameras write
            // a few stray bytes between two segments.
            while *data.get(at)? != 0xFF || matches!(*data.get(at + 1)?, 0x00 | 0xFF) {
                at += 1;
            }
            let kind = data[at + 1];
            if matches!(kind, 0xC0..=0xCF) && !matches!(kind, 0xC4 | 0xC8 | 0xCC) {
                return Some(("jpg", be16(at + 7)?, be16(at + 5)?));
            }
            at += 2 + be16(at + 2)?.max(2) as usize;
        }
    }
    if is_webp(data) {
        return match data.get(12..16)? {
            b"VP8 " => {
                let size = le24(26)? | u32::from(*data.get(29)?) << 24;
                Some(("webp", size & 0x3FFF, (size >> 16) & 0x3FFF))
            }
            b"VP8L" => {
                let size = le24(21)? | u32::from(*data.get(24)?) << 24;
                Some(("webp", (size & 0x3FFF) + 1, ((size >> 14) & 0x3FFF) + 1))
            }
            b"VP8X" => Some(("webp", le24(24)? + 1, le24(27)? + 1)),
            _ => None,
        };
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A 2x3 picture of each kind: the smallest that common tools write.
    const SMALL_PNG: &str =
        "iVBORw0KGgoAAAANSUhEUgAAAAIAAAADCAIAAAA2iEnWAAAAC0lEQVR4nGNggAMAAA8AAUw8VQEAAAAASUVORK5CYII=";

    fn jpeg(before_frame: &[u8]) -> Vec<u8> {
        let mut data = vec![0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x04, 0x4A, 0x46];
        data.extend_from_slice(before_frame);
        data.extend_from_slice(&[0xFF, 0xC0, 0x00, 0x0B, 8, 0x00, 0x03, 0x00, 0x02, 1, 1, 0x11, 0]);
        data
    }

    fn webp(chunk: &[u8]) -> Vec<u8> {
        let mut data = b"RIFF\0\0\0\0WEBP".to_vec();
        data.extend_from_slice(chunk);
        data
    }

    #[test]
    fn the_size_of_a_picture_is_read_from_its_first_bytes() {
        let png = BASE64_STANDARD.decode(SMALL_PNG).unwrap();
        assert_eq!(picture(&png), Some(("png", 2, 3)));
        assert_eq!(picture(&jpeg(&[])), Some(("jpg", 2, 3)));
        assert_eq!(picture(&jpeg(&[0x00, 0x12, 0xFF, 0xFF])), Some(("jpg", 2, 3)));
        let lossy = webp(&[&b"VP8 \0\0\0\0\0\0\0\x9d\x01\x2a"[..], &[2, 0, 3, 0]].concat());
        assert_eq!(picture(&lossy), Some(("webp", 2, 3)));
        // Width 2 and height 3, one less each, 14 bits apiece.
        let lossless = webp(&[&b"VP8L\0\0\0\0\x2f"[..], &(1_u32 | 2 << 14).to_le_bytes()].concat());
        assert_eq!(picture(&lossless), Some(("webp", 2, 3)));
        let extended = webp(&[&b"VP8X\x0a\0\0\0\0\0\0\0"[..], &[1, 0, 0, 2, 0, 0]].concat());
        assert_eq!(picture(&extended), Some(("webp", 2, 3)));
    }

    #[test]
    fn a_picture_cut_short_is_not_one() {
        for whole in [BASE64_STANDARD.decode(SMALL_PNG).unwrap()[..24].to_vec(), jpeg(&[])] {
            for length in 0..whole.len().min(17) {
                assert_eq!(picture(&whole[..length]), None, "{length}");
            }
        }
        for text in ["<svg/>", "GIF89a", "%PDF-1.4", "RIFF"] {
            assert_eq!(picture(text.as_bytes()), None, "{text}");
        }
    }

    #[test]
    fn a_receipt_comes_with_or_without_its_prefix() {
        for data in [
            SMALL_PNG.to_owned(),
            format!("data:image/png;base64,{SMALL_PNG}"),
            format!("{}\r\n{}", &SMALL_PNG[..40], &SMALL_PNG[40..]),
        ] {
            assert_eq!(decode(&data).unwrap().extension, "png");
        }
        for (data, why) in [
            ("", "تصویر رسید خالی است"),
            ("***", "تصویر رسید خوانا نیست"),
            ("aGVsbG8=", "فقط تصویر JPG، PNG یا WebP پذیرفته می‌شود"),
        ] {
            assert!(decode(data).unwrap_err().to_string().contains(why), "{data}");
        }
        assert!(
            decode(&"A".repeat(5 * 1024 * 1024))
                .unwrap_err()
                .to_string()
                .contains("حجم")
        );
    }
}
